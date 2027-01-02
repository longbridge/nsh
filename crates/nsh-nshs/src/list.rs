//! `<List>`'s part of `native:nsh` (`runtime/list.ts`): how its rows
//! changed goes to the core ([`ListDiff`]), and the core's requests for rows
//! go to the list ([`App::bind_list`], [`App::list_item_key`],
//! [`App::list_item_type`]).

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use nsh_core::{NodeId, Op, Prop, list_diff::ListDiff, selection::ListItemKey};
use nshs::{HostModule, Root, TsFunc};

use crate::{App, Shared};

/// Gives a list the core's requests for rows: `(list, [slot, index, …])`.
type Bind = TsFunc<(f64, Vec<f64>), ()>;
/// What a list calls a row: `k` and its key, `-` when the list is not the
/// runtime's, or nothing.
type RowKey = TsFunc<(f64, f64), String>;
/// The number of a row's kind (`itemType`; 0: none).
type RowType = TsFunc<(f64, f64), f64>;

/// See [`Shared::lists`].
#[derive(Default)]
pub(crate) struct Lists {
    handlers: Option<(Root<Bind>, Root<RowKey>, Root<RowType>)>,
    /// How the lists' rows changed since the core was told.
    diffs: HashMap<NodeId, Vec<Rc<ListDiff>>>,
}

impl Lists {
    /// List `id` was collected.
    pub(crate) fn forget(&mut self, id: NodeId) {
        self.diffs.remove(&id);
    }
}

/// `module` with the lists' functions.
pub(crate) fn natives(module: HostModule, shared: &Rc<RefCell<Shared>>) -> HostModule {
    let s = shared.clone();
    // The rows of list `id` went from `before` to `count`, the first `start`
    // and the last `end` staying; those between by key when `olds` and
    // `news` number them (`-1`: no key). Where the rows at `cells` are now
    // (`-1`: gone).
    let module = module.func(
        "listDiff",
        move |id: f64,
              before: f64,
              count: f64,
              start: f64,
              end: f64,
              olds: Vec<f64>,
              news: Vec<f64>,
              cells: Vec<f64>|
              -> Vec<f64> {
            let [before, count, start, end] = [before, count, start, end].map(|n| n as u32);
            let keys = |keys: &[f64]| -> Vec<Option<u32>> {
                keys.iter()
                    .map(|&k| (k >= 0.0).then_some(k as u32))
                    .collect()
            };
            let keyed = (!olds.is_empty() && !news.is_empty())
                .then(|| ListDiff::new_partial(&keys(&olds), &keys(&news)))
                .flatten()
                .map(|d| d.widened(start, end));
            let diff = keyed.unwrap_or_else(|| {
                ListDiff::splice(before, start, before - start - end, count - start - end)
            });
            let olds: Vec<u32> = cells.iter().map(|&i| i as u32).collect();
            let news = diff.new_indices_of(&olds);
            s.borrow_mut()
                .lists
                .diffs
                .entry(id as NodeId)
                .or_default()
                .push(Rc::new(diff));
            news.into_iter()
                .map(|i| i.map_or(-1.0, f64::from))
                .collect()
        },
    );
    let s = shared.clone();
    // Tells the core list `id`'s changes and that it has `count` rows.
    let module = module.func("listChanged", move |id: f64, count: f64| {
        let id = id as NodeId;
        let mut s = s.borrow_mut();
        let diffs = s.lists.diffs.remove(&id).unwrap_or_default();
        s.ops.extend(diffs.into_iter().map(|diff| Op::SetProp {
            id,
            prop: Prop::ListDiff(diff),
        }));
        s.ops.push(Op::SetProp {
            id,
            prop: Prop::Count(count as u32),
        });
    });
    let s = shared.clone();
    // Whether the rows of list `id` have kinds (`itemType`), which the core
    // asks then.
    let module = module.func("listTyped", move |id: f64, typed: bool| {
        s.borrow_mut().ops.push(Op::SetProp {
            id: id as NodeId,
            prop: Prop::ListTyped(typed),
        });
    });
    let s = shared.clone();
    // Cell `id` shows row `index`.
    let module = module.func("bindCell", move |id: f64, index: f64| {
        s.borrow_mut().ops.push(Op::SetProp {
            id: id as NodeId,
            prop: Prop::CellIndex(index as u32),
        });
    });
    let s = shared.clone();
    module.func(
        "setListHandlers",
        move |cx: &mut nshs::HostCx, bind: Bind, key: RowKey, kind: RowType| {
            s.borrow_mut().lists.handlers = Some((
                Root::new(cx, &bind),
                Root::new(cx, &key),
                Root::new(cx, &kind),
            ));
        },
    )
}

impl App {
    /// The core wants rows of `list` in its cells: `(slot, row)` pairs.
    pub fn bind_list(&mut self, list: NodeId, binds: &[(u32, u32)]) {
        let Some(handlers) = self.shared.borrow_mut().lists.handlers.take() else {
            return;
        };
        let flat = binds
            .iter()
            .flat_map(|&(slot, index)| [f64::from(slot), f64::from(index)])
            .collect();
        let result = handlers.0.call(&mut self.vm, (f64::from(list), flat));
        self.shared.borrow_mut().lists.handlers = Some(handlers);
        self.settle(result);
    }

    /// What row `index` of `list` is called (`onSelectionChange`'s ends).
    pub fn list_item_key(&mut self, list: NodeId, index: u32) -> ListItemKey {
        let Some(handlers) = self.shared.borrow_mut().lists.handlers.take() else {
            return ListItemKey::NotMine;
        };
        let result = handlers
            .1
            .call(&mut self.vm, (f64::from(list), f64::from(index)));
        self.shared.borrow_mut().lists.handlers = Some(handlers);
        match result {
            Ok(key) => match key.strip_prefix('k') {
                Some(key) => ListItemKey::Named(key.to_owned()),
                None if key == "-" => ListItemKey::NotMine,
                None => ListItemKey::Failed,
            },
            Err(e) => {
                crate::errors::failed(&self.shared, e.is_interrupt(), &e.to_string());
                ListItemKey::Failed
            }
        }
    }

    /// The kind of row `index` of `list` (`itemType`), which the core keeps
    /// its cells apart by: 0 for none, and when `itemType` threw (reported).
    pub fn list_item_type(&mut self, list: NodeId, index: u32) -> u32 {
        let Some(handlers) = self.shared.borrow_mut().lists.handlers.take() else {
            return 0;
        };
        let result = handlers
            .2
            .call(&mut self.vm, (f64::from(list), f64::from(index)));
        self.shared.borrow_mut().lists.handlers = Some(handlers);
        result.map_or_else(
            |e| {
                crate::errors::failed(&self.shared, e.is_interrupt(), &e.to_string());
                0
            },
            |kind| kind as u32,
        )
    }
}
