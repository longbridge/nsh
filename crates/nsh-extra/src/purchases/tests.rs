use std::{
    future::Future,
    task::{Context, Poll, Waker},
};

use nsh_core::fake::Fake;
use serde_json::json;

use super::*;

fn ready<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("the future waited"),
    }
}

#[test]
fn ids_are_checked() {
    assert_eq!(check_id("com.example.pro"), Ok(()));
    assert!(check_id("").is_err());
    assert!(check_id("has space").is_err());
    assert!(check_id(&"p".repeat(MAX_ID_BYTES + 1)).is_err());
}

#[test]
fn the_fake_store_sells_what_it_is_stocked_with() {
    let fake = FakePurchases::default();
    assert!(!fake.available());
    fake.call(
        "stock",
        &[json!([
            { "id": "pro", "title": "Pro", "displayPrice": "$4.99", "price": 4.99, "currency": "USD" },
            { "id": "coins", "title": "Coins", "description": "100 coins", "displayPrice": "$0.99", "price": 0.99, "currency": "USD" },
        ])],
    )
    .unwrap();
    assert!(fake.available());
    let products = ready(fake.products(vec!["coins".into(), "nope".into(), "pro".into()])).unwrap();
    assert_eq!(
        products.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
        ["coins", "pro"]
    );
    assert_eq!(products[0].description, "100 coins");

    let PurchaseOutcome::Purchased(transaction) = ready(fake.purchase("pro".into())).unwrap()
    else {
        panic!("not purchased");
    };
    assert_eq!(transaction.product_id, "pro");
    assert!(transaction.receipt.is_some());
    assert!(ready(fake.purchase("nope".into())).is_err());
    fake.call("answer", &[json!("cancelled")]).unwrap();
    assert_eq!(
        ready(fake.purchase("coins".into())),
        Ok(PurchaseOutcome::Cancelled)
    );
    fake.call("answer", &[json!("pending")]).unwrap();
    assert_eq!(
        ready(fake.purchase("coins".into())),
        Ok(PurchaseOutcome::Pending)
    );

    assert_eq!(
        ready(fake.restore()).unwrap(),
        std::slice::from_ref(&transaction)
    );
    ready(fake.finish(transaction.id.clone())).unwrap();
    assert!(ready(fake.finish("other".into())).is_err());
    assert_eq!(
        fake.call("transactions", &[]).unwrap(),
        json!([{ "id": transaction.id, "productId": "pro", "finished": true }])
    );

    assert!(fake.call("stock", &[json!([{ "id": "x" }])]).is_err());
    assert!(fake.call("answer", &[json!("maybe")]).is_err());
    assert!(fake.call("open", &[]).is_err());
}
