//! The store of headless runs (`nsh test`): the fake
//! `"nsh-extra/purchases"` ([`nsh_core::fake`]), which the headless driver
//! installs as the module's store before the app starts. Until a test
//! stocks it, there is no store: `Purchases.available()` resolves `false`
//! and calls fail with `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`. A test calls
//! it by name (TS `app.fake("nsh-extra/purchases", method, args)`, Rust
//! `Headless::call_fake`):
//!
//! - `stock` `[products]`: the store sells `products` from now on:
//!   `[{ id, title, description?, displayPrice, price, currency }]`.
//! - `answer` `[status]`: the user answers every purchase from now on with
//!   `"purchased"` (the default once stocked), `"pending"` or
//!   `"cancelled"`.
//! - `transactions` `[]`: the purchases made, in order:
//!   `[{ id, productId, finished }]`. Restoring gives them all.

use std::sync::{Arc, Mutex, MutexGuard};

use nsh_core::{JsonValue, fake::Fake};

use super::{Product, PurchaseError, PurchaseOutcome, PurchasesBackend, StoreFuture, Transaction};

/// The name tests call the fake by.
pub(crate) const NAME: &str = "nsh-extra/purchases";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Answer {
    #[default]
    Purchased,
    Pending,
    Cancelled,
}

#[derive(Default)]
struct Store {
    /// `None` until the test stocks it.
    products: Option<Vec<Product>>,
    answer: Answer,
    /// The purchases made, and whether each was finished.
    transactions: Vec<(Transaction, bool)>,
}

/// The fake store the test stocks.
#[derive(Clone, Default)]
pub(crate) struct FakePurchases(Arc<Mutex<Store>>);

impl FakePurchases {
    fn store(&self) -> MutexGuard<'_, Store> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn ready<T: Send + 'static>(result: Result<T, PurchaseError>) -> StoreFuture<T> {
    Box::pin(std::future::ready(result))
}

impl PurchasesBackend for FakePurchases {
    fn available(&self) -> bool {
        self.store().products.is_some()
    }

    fn products(&self, ids: Vec<String>) -> StoreFuture<Vec<Product>> {
        let store = self.store();
        let stocked = store.products.as_deref().unwrap_or_default();
        let products = ids
            .iter()
            .filter_map(|id| stocked.iter().find(|p| &p.id == id).cloned())
            .collect();
        ready(Ok(products))
    }

    fn purchase(&self, product_id: String) -> StoreFuture<PurchaseOutcome> {
        let mut store = self.store();
        let sold = store
            .products
            .as_deref()
            .is_some_and(|products| products.iter().any(|p| p.id == product_id));
        if !sold {
            return ready(Err(PurchaseError::failed(format!(
                "purchases: the store sells no {product_id:?}"
            ))));
        }
        let outcome = match store.answer {
            Answer::Purchased => {
                let n = store.transactions.len() + 1;
                let transaction = Transaction::new(format!("fake-{n}"), product_id)
                    .receipt(format!("fake-receipt-{n}"));
                store.transactions.push((transaction.clone(), false));
                PurchaseOutcome::Purchased(transaction)
            }
            Answer::Pending => PurchaseOutcome::Pending,
            Answer::Cancelled => PurchaseOutcome::Cancelled,
        };
        ready(Ok(outcome))
    }

    fn restore(&self) -> StoreFuture<Vec<Transaction>> {
        let transactions = self
            .store()
            .transactions
            .iter()
            .map(|(t, _)| t.clone())
            .collect();
        ready(Ok(transactions))
    }

    fn finish(&self, transaction_id: String) -> StoreFuture<()> {
        let mut store = self.store();
        match store
            .transactions
            .iter_mut()
            .find(|(t, _)| t.id == transaction_id)
        {
            Some((_, finished)) => {
                *finished = true;
                ready(Ok(()))
            }
            None => ready(Err(PurchaseError::failed(format!(
                "purchases: no transaction {transaction_id:?}"
            )))),
        }
    }
}

fn product(value: &JsonValue) -> Result<Product, String> {
    let object = value.as_object().ok_or("a product is an object")?;
    let text = |key: &str, required: bool| match object.get(key) {
        Some(JsonValue::String(s)) => Ok(s.clone()),
        None | Some(JsonValue::Null) if !required => Ok(String::new()),
        _ => Err(format!("a product's `{key}` is a string")),
    };
    let id = text("id", true)?;
    super::check_id(&id)?;
    let price = object
        .get("price")
        .and_then(JsonValue::as_f64)
        .ok_or("a product's `price` is a number")?;
    Ok(Product::new(
        id,
        text("title", true)?,
        text("displayPrice", true)?,
        price,
        text("currency", true)?,
    )
    .description(text("description", false)?))
}

impl Fake for FakePurchases {
    fn install(&self) {
        // A new app: an earlier one's store and purchases are gone.
        *self.store() = Store::default();
        super::set_backend(Some(Arc::new(self.clone())));
    }

    fn call(&self, method: &str, args: &[JsonValue]) -> Result<JsonValue, String> {
        match method {
            "stock" => {
                let products = args
                    .first()
                    .and_then(JsonValue::as_array)
                    .ok_or("give the products, an array")?
                    .iter()
                    .map(product)
                    .collect::<Result<Vec<_>, _>>()?;
                self.store().products = Some(products);
                Ok(JsonValue::Null)
            }
            "answer" => {
                let answer = match args.first().and_then(JsonValue::as_str) {
                    Some("purchased") => Answer::Purchased,
                    Some("pending") => Answer::Pending,
                    Some("cancelled") => Answer::Cancelled,
                    _ => {
                        return Err(
                            "the answer is \"purchased\", \"pending\" or \"cancelled\"".into()
                        );
                    }
                };
                self.store().answer = answer;
                Ok(JsonValue::Null)
            }
            "transactions" => Ok(JsonValue::Array(
                self.store()
                    .transactions
                    .iter()
                    .map(|(t, finished)| {
                        JsonValue::from_iter([
                            ("id", JsonValue::from(t.id.clone())),
                            ("productId", JsonValue::from(t.product_id.clone())),
                            ("finished", JsonValue::Bool(*finished)),
                        ])
                    })
                    .collect(),
            )),
            _ => Err(format!(
                "the fake {NAME:?} has no method {method:?} (stock, answer, transactions)"
            )),
        }
    }
}
