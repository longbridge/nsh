//! Keyed row matching stays in Rust; the browser supplies row closures.
use std::{cell::RefCell, collections::HashMap};

use nsh_core::{element::PropError, js::host::HostInput};

use super::values::{Value, invoke};

const INDEX_BITS: u32 = 24;
const INDEX_MASK: u64 = (1 << INDEX_BITS) - 1;
const MAX_INDEX: usize = INDEX_MASK as usize;
const MAX_GEN: u32 = 1 << 28;
const MAX_HANDLE: u64 = ((MAX_GEN as u64) << INDEX_BITS) | INDEX_MASK;

#[derive(Clone, Hash, PartialEq, Eq)]
enum Key {
    Object(u32),
    String(String),
    BigInt(String),
    Symbol(u32),
    Number(u64),
    Primitive(u32),
}
impl Key {
    fn of(value: &Value) -> Result<Self, PropError> {
        Ok(match value.kind() {
            3 => {
                let number = value.as_number().unwrap_or(f64::NAN);
                // Match the native rows' SameValueZero semantics.
                Self::Number(
                    if number == 0.0 {
                        0.0
                    } else if number.is_nan() {
                        f64::NAN
                    } else {
                        number
                    }
                    .to_bits(),
                )
            }
            4 => Self::String(value.as_string().unwrap_or_default()),
            5..=7 => Self::Object(invoke(33, value.0, 0, 0, 0.0) as u32),
            0..=2 => Self::Primitive(value.0),
            8 => Self::Symbol(invoke(33, value.0, 0, 0, 0.0) as u32),
            9 => Self::BigInt(
                Value::checked(invoke(43, value.0, 0, 0, 0.0))?
                    .as_string()
                    .unwrap_or_default(),
            ),
            _ => return Err(PropError("unknown row key kind".into())),
        })
    }
}
struct Row {
    key: Key,
    _key_value: Value,
    value: Value,
}
enum RowState {
    Vacant,
    Active(Vec<Row>),
    Updating,
}
struct RowSlot {
    generation: u32,
    state: RowState,
}
#[derive(Default)]
struct RowTable {
    slots: Vec<RowSlot>,
    free: Vec<u32>,
}
impl RowTable {
    #[inline]
    fn pack(index: u32, generation: u32) -> f64 {
        (((generation as u64) << INDEX_BITS) | (index as u64)) as f64
    }

    #[inline]
    fn unpack(raw: f64) -> Option<(usize, u32)> {
        if !raw.is_finite() || raw < 0.0 || raw.fract() != 0.0 || raw > MAX_HANDLE as f64 {
            return None;
        }
        let bits = raw as u64;
        let generation = (bits >> INDEX_BITS) as u32;
        if generation == 0 || generation >= MAX_GEN {
            return None;
        }
        Some(((bits & INDEX_MASK) as usize, generation))
    }

    fn alloc(&mut self) -> Result<f64, PropError> {
        if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            slot.state = RowState::Active(Vec::new());
            return Ok(Self::pack(index, slot.generation));
        }
        let index = self.slots.len();
        if index > MAX_INDEX {
            return Err(PropError("row list IDs exhausted".into()));
        }
        self.slots.push(RowSlot {
            generation: 1,
            state: RowState::Active(Vec::new()),
        });
        Ok(Self::pack(index as u32, 1))
    }

    fn get_mut(&mut self, index: usize, generation: u32) -> Option<&mut RowSlot> {
        let slot = self.slots.get_mut(index)?;
        if slot.generation == generation && !matches!(slot.state, RowState::Vacant) {
            Some(slot)
        } else {
            None
        }
    }

    fn remove(&mut self, index: usize, generation: u32) -> Option<Vec<Row>> {
        let slot = self.get_mut(index, generation)?;
        let prev = std::mem::replace(&mut slot.state, RowState::Vacant);
        if let Some(next_gen) = slot.generation.checked_add(1).filter(|&g| g < MAX_GEN) {
            slot.generation = next_gen;
            self.free.push(index as u32);
        } else {
            // Retire the slot once its generation counter reaches MAX_GEN so
            // stale handles can never alias a future allocation.
            slot.generation = MAX_GEN;
        }
        match prev {
            RowState::Active(rows) => Some(rows),
            RowState::Updating | RowState::Vacant => None,
        }
    }
}
#[derive(Default)]
pub(super) struct Rows {
    lists: RefCell<RowTable>,
}
impl Rows {
    fn dispose(row: Row) {
        if let Ok(dispose) = row.value.get("dispose") {
            let _ = Value::array([]).and_then(|args| dispose.call(&Value(0), &args));
        }
    }
    pub(super) fn call(&self, op: u32, args: &Value) -> Result<Value, PropError> {
        if op == 310 {
            let handle = self.lists.borrow_mut().alloc()?;
            return Ok(Value::number(handle));
        }
        let raw_id = args
            .index(0)?
            .as_number()
            .ok_or_else(|| PropError("invalid row list".into()))?;
        let handle = RowTable::unpack(raw_id);
        if op == 312 {
            let old = handle
                .and_then(|(index, generation)| self.lists.borrow_mut().remove(index, generation))
                .unwrap_or_default();
            for row in old {
                Self::dispose(row);
            }
            return Ok(Value(0));
        }
        let Some((index, generation)) = handle else {
            return Err(PropError("row list disposed".into()));
        };
        let old = {
            let mut lists = self.lists.borrow_mut();
            let Some(slot) = lists.get_mut(index, generation) else {
                return Err(PropError("row list disposed".into()));
            };
            match std::mem::replace(&mut slot.state, RowState::Updating) {
                RowState::Active(rows) => rows,
                RowState::Updating | RowState::Vacant => {
                    return Err(PropError("row list disposed or updating".into()));
                }
            }
        };
        let mut old: Vec<_> = old.into_iter().map(Some).collect();
        let mut keys: HashMap<Key, Vec<usize>> = HashMap::new();
        // Key values remain retained, so object identities cannot disappear.
        for (index, row) in old.iter().enumerate().rev() {
            let row = row.as_ref().unwrap();
            keys.entry(row.key.clone()).or_default().push(index);
        }
        let mut next = Vec::new();
        let result = (|| {
            let items = args.index(1)?;
            let factory = args.index(2)?;
            let key_fn = args.index(3)?;
            let length = items.length()?.unwrap_or(0);
            if length > 1_000_000 {
                return Err(PropError("row count exceeds traversal limit".into()));
            }
            for index in 0..length {
                let item = items.index(index)?;
                let position = Value::number(index as f64);
                let key_value = if key_fn.kind() == 6 {
                    key_fn.call(&Value(0), &Value::array([item.clone(), position.clone()])?)?
                } else if key_fn.as_string().as_deref() == Some("index") {
                    position.clone()
                } else {
                    item.clone()
                };
                let key = Key::of(&key_value)?;
                if let Some(row) = keys
                    .get_mut(&key)
                    .and_then(Vec::pop)
                    .and_then(|index| old[index].take())
                {
                    let result = (|| {
                        for (name, value) in [("item", item), ("index", position)] {
                            let signal = row.value.get(name)?;
                            signal
                                .get("set")?
                                .call(&Value(0), &Value::array([value])?)?;
                        }
                        Ok::<_, PropError>(())
                    })();
                    next.push(row);
                    result?;
                } else {
                    let value = factory.call(&Value(0), &Value::array([item, position])?)?;
                    next.push(Row {
                        key,
                        _key_value: key_value,
                        value,
                    });
                }
            }
            Value::array(
                next.iter()
                    .map(|row| row.value.get("output"))
                    .collect::<Result<Vec<_>, _>>()?,
            )
        })();
        for row in old.into_iter().flatten() {
            Self::dispose(row);
        }
        let mut lists = self.lists.borrow_mut();
        let Some(slot) = lists.get_mut(index, generation) else {
            drop(lists);
            for row in next {
                Self::dispose(row);
            }
            return result.and_then(|_| Value::array([]));
        };
        slot.state = RowState::Active(next);
        drop(lists);
        result
    }
}
