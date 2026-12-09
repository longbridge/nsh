//! `Purchases`' JS face (TS: `import { Purchases } from "nsh-extra"`),
//! named as its TypeScript types (`Product`, `PurchaseResult`,
//! `PurchaseStatus`, `Transaction`).

use nsh_core::prelude::*;

use super::{MAX_ID_BYTES, MAX_PRODUCTS, PurchaseOutcome};

/// In-app products sold through the app store, which the embedding app's
/// store binding answers (the test's fake store in headless runs).
#[module]
pub(crate) struct Purchases;

#[module]
impl Purchases {
    /// Resolves with whether the user can buy here: `true` once the app's
    /// store binding sells; `false` elsewhere, where every call rejects with
    /// `ERR_FEATURE_UNAVAILABLE_ON_PLATFORM`.
    pub(crate) async fn available() -> bool {
        super::available().await
    }

    /// Resolves with the products of `ids` the store sells, in their order,
    /// localized for the user's storefront; ids the store does not know are
    /// left out. Rejects with a `RangeError` for more than 100 ids or an id
    /// over 255 bytes, a `TypeError` for an empty id or one with
    /// whitespace.
    pub(crate) fn products(ids: Vec<String>) -> Result<Later<Vec<Product>>, JsError> {
        if ids.len() > MAX_PRODUCTS {
            return Err(JsError::Range(format!(
                "purchases: at most {MAX_PRODUCTS} products at once"
            )));
        }
        for id in &ids {
            check_id(id)?;
        }
        Ok(Later::new(async move {
            match super::products(ids).await {
                Ok(products) => Ok(products.into_iter().map(Product::from).collect()),
                Err(error) => Err(error.to_js()),
            }
        }))
    }

    /// Asks the user to buy `productId` and resolves with how it ended:
    /// `{ status: "purchased", transaction }` (deliver it, then `finish`
    /// the transaction), `{ status: "pending", transaction: null }`
    /// (waiting for approval) or `{ status: "cancelled", transaction: null
    /// }`. Rejects as `products` does for the id, and with the store's
    /// error when the purchase fails.
    pub(crate) fn purchase(product_id: String) -> Result<Later<PurchaseResult>, JsError> {
        check_id(&product_id)?;
        Ok(Later::new(async move {
            match super::purchase(&product_id).await {
                Ok(outcome) => Ok(PurchaseResult::from(outcome)),
                Err(error) => Err(error.to_js()),
            }
        }))
    }

    /// Resolves with the user's purchases the store still has
    /// (non-consumables, subscriptions), on any device of theirs.
    pub(crate) async fn restore() -> Result<Vec<Transaction>, JsError> {
        match super::restore().await {
            Ok(transactions) => Ok(transactions.into_iter().map(Transaction::from).collect()),
            Err(error) => Err(error.to_js()),
        }
    }

    /// Tells the store the app delivered the transaction `transactionId`;
    /// until then the store gives it again (`restore`, the next launch).
    pub(crate) fn finish(transaction_id: String) -> Result<Later<()>, JsError> {
        check_id(&transaction_id)?;
        Ok(Later::new(async move {
            super::finish(&transaction_id)
                .await
                .map_err(|error| error.to_js())
        }))
    }
}

fn check_id(id: &str) -> Result<(), JsError> {
    if id.len() > MAX_ID_BYTES {
        return Err(JsError::Range(format!(
            "purchases: an id has at most {MAX_ID_BYTES} bytes"
        )));
    }
    super::check_id(id).map_err(JsError::Type)
}

/// A product of the store.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub(crate) struct Product {
    /// Its id in the store.
    id: String,
    /// Its name, localized.
    title: String,
    /// What it is, localized.
    description: String,
    /// Its price as the store shows it (`"$4.99"`).
    display_price: String,
    /// Its price as a number, in `currency`.
    price: f64,
    /// The ISO 4217 code of its currency (`"USD"`).
    currency: String,
}

impl From<super::Product> for Product {
    fn from(product: super::Product) -> Self {
        Self {
            id: product.id,
            title: product.title,
            description: product.description,
            display_price: product.display_price,
            price: product.price,
            currency: product.currency,
        }
    }
}

/// A purchase the store completed.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub(crate) struct Transaction {
    /// Its id in the store.
    id: String,
    /// The product bought.
    product_id: String,
    /// The store's signed proof of it for the app's server to verify
    /// (StoreKit's JWS, Play's purchase token); `null` where the store
    /// gives none.
    receipt: Option<String>,
}

impl From<super::Transaction> for Transaction {
    fn from(transaction: super::Transaction) -> Self {
        Self {
            id: transaction.id,
            product_id: transaction.product_id,
            receipt: transaction.receipt,
        }
    }
}

/// How `Purchases.purchase` ended.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PropEnum)]
pub(crate) enum PurchaseStatus {
    /// Bought.
    #[prop(rename = "purchased")]
    Purchased,
    /// Waiting for approval or payment.
    #[prop(rename = "pending")]
    Pending,
    /// The user cancelled.
    #[default]
    #[prop(rename = "cancelled")]
    Cancelled,
}

/// What `Purchases.purchase` resolves with.
#[derive(Debug, Clone, Default, PartialEq, JsObject)]
pub(crate) struct PurchaseResult {
    /// `"purchased"`, `"pending"` or `"cancelled"`.
    status: PurchaseStatus,
    /// The transaction when purchased; `null` otherwise.
    transaction: Option<Transaction>,
}

impl From<PurchaseOutcome> for PurchaseResult {
    fn from(outcome: PurchaseOutcome) -> Self {
        match outcome {
            PurchaseOutcome::Purchased(transaction) => Self {
                status: PurchaseStatus::Purchased,
                transaction: Some(transaction.into()),
            },
            PurchaseOutcome::Pending => Self {
                status: PurchaseStatus::Pending,
                transaction: None,
            },
            PurchaseOutcome::Cancelled => Self {
                status: PurchaseStatus::Cancelled,
                transaction: None,
            },
        }
    }
}
