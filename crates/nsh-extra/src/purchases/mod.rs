//! `Purchases` (feature `purchases`): in-app products sold through the
//! app store: the products' localized details, a purchase the user
//! confirms, the purchases restored on a new device, and each transaction
//! finished once the app delivered it.
//!
//! The module checks what the app asks (product ids of 1 to
//! [`MAX_ID_BYTES`] bytes, at most [`MAX_PRODUCTS`] at once) and keeps
//! the API the same on every store; the store answers. An app verifies a
//! transaction on its server before it unlocks content: the transaction's
//! [`Transaction::receipt`] is the store's signed proof.
//!
//! # Stores
//!
//! The store is a [`PurchasesBackend`] ([`set_backend`]): the embedding
//! app's binding to StoreKit or Play Billing, a payment SDK it ships, or a
//! test's. NSH links no store SDK itself (Play Billing is a library each
//! app adds, StoreKit 2 is Swift-only), so without a backend [`available`]
//! is false and every call fails with `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`.
//! Headless runs use the module's fake store (`"nsh-extra/purchases"`,
//! `fake.rs`), which a test stocks and answers through `app.fake`.

pub(crate) mod fake;
mod js;

use std::{
    fmt,
    future::Future,
    pin::Pin,
    sync::{Arc, RwLock},
};

use nsh_core::element::codes;

pub(crate) use self::{fake::FakePurchases, js::Purchases};

/// The most products asked at once.
pub const MAX_PRODUCTS: usize = 100;

/// The most bytes of a product's or a transaction's id.
pub const MAX_ID_BYTES: usize = 255;

/// A product of the store, as the user's storefront shows it.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Product {
    /// Its id in the store.
    pub id: String,
    /// Its name, localized.
    pub title: String,
    /// What it is, localized.
    pub description: String,
    /// Its price as the store shows it (`"$4.99"`).
    pub display_price: String,
    /// Its price as a number, in [`Self::currency`].
    pub price: f64,
    /// The ISO 4217 code of its currency (`"USD"`).
    pub currency: String,
}

impl Product {
    /// The product `id` titled `title`, shown as `display_price`
    /// (`price` in `currency`).
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        display_price: impl Into<String>,
        price: f64,
        currency: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            display_price: display_price.into(),
            price,
            currency: currency.into(),
            ..Self::default()
        }
    }

    /// Describes it as `description`.
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }
}

/// A purchase the store completed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Transaction {
    /// Its id in the store.
    pub id: String,
    /// The product bought.
    pub product_id: String,
    /// The store's signed proof of it (StoreKit's JWS, Play's purchase
    /// token), for the app's server to verify; `None` where the store
    /// gives none.
    pub receipt: Option<String>,
}

impl Transaction {
    /// The transaction `id` of `product_id`.
    pub fn new(id: impl Into<String>, product_id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            product_id: product_id.into(),
            receipt: None,
        }
    }

    /// Proves it with `receipt`.
    pub fn receipt(mut self, receipt: impl Into<String>) -> Self {
        self.receipt = Some(receipt.into());
        self
    }
}

/// How a purchase ended.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PurchaseOutcome {
    /// Bought: deliver it, then [`finish`] the transaction.
    Purchased(Transaction),
    /// Waiting for someone else (Ask to Buy, a pending payment): the store
    /// tells the app later, through its backend.
    Pending,
    /// The user cancelled.
    Cancelled,
}

/// Why a call of the store failed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PurchaseError {
    /// A stable code the app can branch on
    /// (`ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`); `None` for the store's
    /// other failures.
    pub code: Option<String>,
    /// What went wrong, in words.
    pub message: String,
}

impl PurchaseError {
    /// A failure of the store, with no code.
    pub fn failed(message: impl Into<String>) -> Self {
        Self {
            code: None,
            message: message.into(),
        }
    }

    /// There is no store here.
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self {
            code: Some(codes::UNAVAILABLE.into()),
            message: message.into(),
        }
    }

    pub(crate) fn to_js(&self) -> nsh_core::element::JsError {
        use nsh_core::element::JsError;
        match &self.code {
            Some(code) => JsError::Error(self.message.clone()).with_code(code),
            None => JsError::Error(self.message.clone()),
        }
    }
}

impl fmt::Display for PurchaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PurchaseError {}

/// What a store answers, later.
pub type StoreFuture<T> = Pin<Box<dyn Future<Output = Result<T, PurchaseError>> + Send>>;

/// The store: an embedding app's binding to StoreKit or Play Billing, or a
/// test's. Ids are checked before they reach it.
pub trait PurchasesBackend: Send + Sync {
    /// Whether the user can buy here ([`available`]).
    fn available(&self) -> bool;

    /// The products of `ids` the store sells, in their order; ids it
    /// does not know are left out.
    fn products(&self, ids: Vec<String>) -> StoreFuture<Vec<Product>>;

    /// Asks the user to buy `product_id`.
    fn purchase(&self, product_id: String) -> StoreFuture<PurchaseOutcome>;

    /// The user's purchases the store still has (non-consumables,
    /// subscriptions), on any device of theirs.
    fn restore(&self) -> StoreFuture<Vec<Transaction>>;

    /// Tells the store the app delivered `transaction_id`: until then, the
    /// store gives it again.
    fn finish(&self, transaction_id: String) -> StoreFuture<()>;
}

/// The store ([`set_backend`]).
static BACKEND: RwLock<Option<Arc<dyn PurchasesBackend>>> = RwLock::new(None);

/// Sells through `backend` from now on (`None`: no store). Process-wide,
/// as the store's account is the device's.
pub fn set_backend(backend: Option<Arc<dyn PurchasesBackend>>) {
    *BACKEND.write().unwrap_or_else(|e| e.into_inner()) = backend;
}

fn store() -> Result<Arc<dyn PurchasesBackend>, PurchaseError> {
    BACKEND
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .filter(|store| store.available())
        .ok_or_else(|| PurchaseError::unavailable("purchases: there is no store here"))
}

/// Checks a product's or a transaction's id: 1 to [`MAX_ID_BYTES`]
/// bytes, without whitespace or control characters.
pub(crate) fn check_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Err(format!("purchases: an id has 1 to {MAX_ID_BYTES} bytes"));
    }
    if id.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "purchases: {id:?} is not an id: it has whitespace or control characters"
        ));
    }
    Ok(())
}

/// Whether the user can buy here (TS: `Purchases.available()`): a store
/// is set and can sell. In a task.
pub async fn available() -> bool {
    store().is_ok()
}

/// The products of `ids` (at most [`MAX_PRODUCTS`]) the store sells, in
/// their order. In a task.
pub async fn products(ids: Vec<String>) -> Result<Vec<Product>, PurchaseError> {
    if ids.len() > MAX_PRODUCTS {
        return Err(PurchaseError::failed(format!(
            "purchases: at most {MAX_PRODUCTS} products at once"
        )));
    }
    for id in &ids {
        check_id(id).map_err(PurchaseError::failed)?;
    }
    store()?.products(ids).await
}

/// Asks the user to buy `product_id` and resolves with how it ended. In a
/// task.
pub async fn purchase(product_id: &str) -> Result<PurchaseOutcome, PurchaseError> {
    check_id(product_id).map_err(PurchaseError::failed)?;
    store()?.purchase(product_id.to_owned()).await
}

/// The user's purchases the store still has. In a task.
pub async fn restore() -> Result<Vec<Transaction>, PurchaseError> {
    store()?.restore().await
}

/// Tells the store the app delivered `transaction_id`. In a task.
pub async fn finish(transaction_id: &str) -> Result<(), PurchaseError> {
    check_id(transaction_id).map_err(PurchaseError::failed)?;
    store()?.finish(transaction_id.to_owned()).await
}

#[cfg(test)]
mod tests;
