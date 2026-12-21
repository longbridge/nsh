//! A host supplies positions through the same Rust API as the platform.

use std::{
    sync::{Arc, mpsc},
    task::{Context, Poll, Waker},
};

use nsh_extra::location::{
    self, Authorization, AuthorizationFuture, LocationBackend, LocationError, LocationRequest,
    LocationSink, Position,
};

struct Host {
    started: mpsc::Sender<(u64, LocationSink)>,
    stopped: mpsc::Sender<u64>,
}

impl LocationBackend for Host {
    fn available(&self) -> bool {
        true
    }

    fn authorization(&self) -> AuthorizationFuture {
        Box::pin(std::future::ready(Authorization::NotDetermined))
    }

    fn request_authorization(&self) -> AuthorizationFuture {
        Box::pin(std::future::ready(Authorization::WhenInUse))
    }

    fn start(&self, id: u64, request: LocationRequest, once: bool, sink: LocationSink) {
        if once {
            sink.position(Position::new(48.8566, 2.3522, 5.0, 0.0));
        } else {
            assert_eq!(request.distance_filter, Some(10.0));
        }
        self.started.send((id, sink)).unwrap();
    }

    fn stop(&self, id: u64) {
        self.stopped.send(id).unwrap();
    }
}

/// All the host's answers are ready on the first poll.
fn ready<F: Future>(future: F) -> F::Output {
    let mut cx = Context::from_waker(Waker::noop());
    match std::pin::pin!(future).poll(&mut cx) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("the host did not answer"),
    }
}

#[test]
fn a_read_stops_on_the_backend_that_started_it() {
    let (started, starts) = mpsc::channel();
    let (stopped, stops) = mpsc::channel();
    location::set_backend(Some(Arc::new(Host { started, stopped })));
    assert!(location::available());
    assert_eq!(
        ready(location::authorization()),
        Authorization::NotDetermined
    );
    assert_eq!(
        ready(location::request_authorization()),
        Ok(Authorization::WhenInUse)
    );

    let mut request = LocationRequest::default();
    let fix = ready(location::current(request)).unwrap();
    let (once, sink) = starts.try_recv().unwrap();
    assert_eq!(fix.latitude, 48.8566);
    assert_eq!(stops.try_recv(), Ok(once));
    assert!(sink.is_ended());

    request.distance_filter = Some(10.0);
    let mut watch = location::watch(request);
    let (id, sink) = starts.try_recv().unwrap();
    let mut other = location::watch(request);
    let (other_id, other_sink) = starts.try_recv().unwrap();
    location::set_backend(None);
    // Stopping one active watch must leave the other one alone.
    other.stop();
    drop(other);
    assert_eq!(stops.try_recv(), Ok(other_id));
    assert!(!other_sink.position(fix));
    assert!(sink.position(fix));
    assert!(sink.position(fix));
    let error = LocationError::new(LocationError::DENIED, "permission revoked");
    assert!(sink.fail(error.clone()));
    assert_eq!(ready(watch.next()), Some(Ok(fix)));
    // The module filtered the duplicate position before the terminal error.
    assert_eq!(ready(watch.next()), Some(Err(error)));
    assert_eq!(ready(watch.next()), None);
    watch.stop();
    drop(watch);
    assert_eq!(stops.try_recv(), Ok(id));
    assert!(stops.try_recv().is_err());
    assert!(!sink.position(fix));
}
