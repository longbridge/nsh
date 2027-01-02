//! Connecting to a host by its addresses, for `net` and both WebSocket APIs.

use std::{future::poll_fn, io, net::SocketAddr, pin::Pin, task::Poll, time::Duration};

use tokio::net::TcpStream;

/// How long an address has to answer before the next one is tried beside it
/// (RFC 8305's connection attempt delay).
const NEXT_ADDRESS: Duration = Duration::from_millis(250);

/// A connection to the first of a host's `addresses` that answers, or the last
/// error (`None` without an address). They are tried in order, the next one
/// as soon as one fails or has not answered for [`NEXT_ADDRESS`]: behind a
/// broken IPv6 route an address gives no error for minutes.
pub(crate) async fn connect(
    addresses: impl Iterator<Item = SocketAddr>,
) -> Result<TcpStream, Option<io::Error>> {
    first(addresses, TcpStream::connect).await
}

/// [`connect`] with `attempt` making the connections.
async fn first<T, F: Future<Output = io::Result<T>>>(
    addresses: impl Iterator<Item = SocketAddr>,
    attempt: impl Fn(SocketAddr) -> F,
) -> Result<T, Option<io::Error>> {
    let mut addresses = addresses.peekable();
    let mut attempts: Vec<Pin<Box<F>>> = Vec::new();
    let mut last_error = None;
    loop {
        if let Some(address) = addresses.next() {
            attempts.push(Box::pin(attempt(address)));
        } else if attempts.is_empty() {
            return Err(last_error);
        }
        // The outcome of the first attempt to end, which is then over.
        let ended = poll_fn(|cx| {
            let ended = attempts.iter_mut().enumerate().find_map(|(at, made)| {
                match made.as_mut().poll(cx) {
                    Poll::Ready(outcome) => Some((at, outcome)),
                    Poll::Pending => None,
                }
            });
            match ended {
                Some((at, outcome)) => {
                    drop(attempts.remove(at));
                    Poll::Ready(outcome)
                }
                None => Poll::Pending,
            }
        });
        let outcome = if addresses.peek().is_some() {
            match tokio::time::timeout(NEXT_ADDRESS, ended).await {
                Ok(outcome) => outcome,
                Err(_) => continue,
            }
        } else {
            ended.await
        };
        match outcome {
            Ok(connected) => return Ok(connected),
            Err(error) => last_error = Some(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, future::pending};

    use futures_util::FutureExt as _;

    use super::*;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
    }

    /// What `work` gives, which must not wait for an address forever.
    fn run<T>(work: impl Future<Output = T>) -> T {
        runtime()
            .block_on(async { tokio::time::timeout(Duration::from_secs(10), work).await })
            .expect("still waiting")
    }

    /// `count` addresses, with the ports 1, 2, ...
    fn addresses(count: u16) -> impl Iterator<Item = SocketAddr> {
        (1..=count).map(|port| SocketAddr::from(([127, 0, 0, 1], port)))
    }

    #[test]
    fn the_next_address_is_tried_while_one_does_not_answer() {
        let tried = RefCell::new(Vec::new());
        let connected = run(first(addresses(3), |address| {
            tried.borrow_mut().push(address.port());
            async move {
                match address.port() {
                    1 => pending::<io::Result<u16>>().await,
                    port => Ok(port),
                }
            }
        }));
        assert_eq!(connected.unwrap(), 2);
        assert_eq!(tried.into_inner(), [1, 2]);
    }

    #[test]
    fn a_slow_address_still_answers_after_the_next_was_tried() {
        let connected = run(first(addresses(2), |address| async move {
            match address.port() {
                1 => {
                    tokio::time::sleep(NEXT_ADDRESS * 2).await;
                    Ok(1)
                }
                _ => pending::<io::Result<u16>>().await,
            }
        }));
        assert_eq!(connected.unwrap(), 1);
    }

    #[test]
    fn a_failed_address_is_followed_at_once_and_the_last_error_is_the_answer() {
        let runtime = runtime();
        let _time = runtime.enter();
        let fails_but = |good: u16| {
            move |address: SocketAddr| async move {
                match address.port() {
                    port if port == good => Ok(port),
                    port => Err(io::Error::other(port.to_string())),
                }
            }
        };
        let answer = |count, good| {
            first(addresses(count), fails_but(good))
                .now_or_never()
                .expect("no wait")
                .map_err(|error| error.map(|error| error.to_string()))
        };
        assert_eq!(answer(3, 3), Ok(3));
        assert_eq!(answer(3, 9), Err(Some("3".to_owned())));
        assert_eq!(answer(0, 9), Err(None));
    }
}
