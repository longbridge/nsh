//! What of an app's code ran (`nsh test --coverage`): the counters of the
//! modules `crate::jsx::Coverage` compiled.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use nshs::HostModule;

use crate::Shared;

/// `nsh:coverage`, which the modules call.
pub(crate) const RUNTIME: &str = "\
import { cover as __cover, hit as __hit } from \"native:nsh-coverage\";
export function cover(module: number, path: string, points: string): void { __cover(module, path, points); }
export function hit(module: number, point: number): void { __hit(module, point); }
";

/// A module of the app and how often its counters were passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Covered {
    /// Its path in the app.
    pub path: String,
    /// The line of each counter, and the name of the function whose calls
    /// it counts.
    pub points: Vec<(u32, Option<String>)>,
    /// Each counter's count.
    pub hits: Vec<u64>,
}

/// The counters of the modules, by their numbers.
#[derive(Default)]
pub(crate) struct Counters {
    /// The path and the points (JSON) of each that began.
    modules: HashMap<u32, (String, String)>,
    /// (A function may run before its module begins.)
    hits: HashMap<u32, Vec<u64>>,
}

impl Counters {
    /// The modules that ran.
    pub(crate) fn covered(&self) -> Result<Vec<Covered>, String> {
        let mut covered = Vec::new();
        for (module, (path, points)) in &self.modules {
            let points: Vec<_> =
                serde_json::from_str(points).map_err(|e| format!("the counters of {path}: {e}"))?;
            let mut hits = self.hits.get(module).cloned().unwrap_or_default();
            hits.resize(points.len(), 0);
            let path = path.clone();
            covered.push(Covered { path, points, hits });
        }
        Ok(covered)
    }
}

/// `native:nsh-coverage`.
pub(crate) fn module(shared: &Rc<RefCell<Shared>>) -> HostModule {
    let s = shared.clone();
    let module = HostModule::new("native:nsh-coverage").func(
        "cover",
        move |module: f64, path: String, points: String| {
            let mut s = s.borrow_mut();
            s.coverage.modules.insert(module as u32, (path, points));
        },
    );
    let s = shared.clone();
    module.func("hit", move |module: f64, point: f64| {
        let mut s = s.borrow_mut();
        let hits = s.coverage.hits.entry(module as u32).or_default();
        let point = point as usize;
        if hits.len() <= point {
            hits.resize(point + 1, 0);
        }
        hits[point] += 1;
    })
}
