//! A host supplies positions through the same Rust API as the platform.

use std::{
    sync::{Arc, mpsc},
    task::{Context, Poll, Waker},
};

use nsh_extra::location::{
    self, Authorization, AuthorizationFuture, LocationBackend, LocationControl, LocationError,
    LocationRequest, LocationSink, Position,
};

struct Host(mpsc::Sender<(LocationRequest, LocationSink, mpsc::Receiver<()>)>);

struct Control(LocationSink, mpsc::Sender<()>);

impl LocationControl for Control {
    fn stop(&mut self) {
        assert!(self.0.is_ended());
        self.1.send(()).unwrap();
    }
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

    fn start(&self, request: LocationRequest, sink: LocationSink) -> Box<dyn LocationControl> {
        let (stop, stopped) = mpsc::channel();
        self.0.send((request, sink.clone(), stopped)).unwrap();
        Box::new(Control(sink, stop))
    }
}

/// A permission or a report already sent by the host.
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
    location::set_backend(Some(Arc::new(Host(started))));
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
    request.timeout = Some(std::time::Duration::from_secs(3));
    request.distance_filter = Some(10.0);
    let mut current = Box::pin(location::current(request));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(current.as_mut().poll(&mut cx).is_pending());
    let (asked, sink, stopped) = starts.try_recv().unwrap();
    assert_eq!(asked.timeout, request.timeout);
    assert_eq!(asked.distance_filter, None);
    let fix = Position::new(48.8566, 2.3522, 5.0, 0.0);
    assert!(sink.position(fix));
    assert!(sink.position(Position::new(40.0, 3.0, 5.0, 0.0)));
    assert_eq!(current.as_mut().poll(&mut cx), Poll::Ready(Ok(fix)));
    assert_eq!(stopped.try_recv(), Ok(()));
    assert!(!sink.position(fix));

    let mut cancelled = Box::pin(location::current(request));
    assert!(cancelled.as_mut().poll(&mut cx).is_pending());
    let (_, sink, stopped) = starts.try_recv().unwrap();
    drop(cancelled);
    assert_eq!(stopped.try_recv(), Ok(()));
    assert!(!sink.position(fix));

    let mut watch = location::watch(request);
    let (asked, sink, stopped) = starts.try_recv().unwrap();
    assert_eq!(asked.distance_filter, request.distance_filter);
    assert_eq!(asked.timeout, None);
    let mut other = location::watch(request);
    let (_, other_sink, other_stopped) = starts.try_recv().unwrap();
    location::set_backend(None);
    // Stopping one active watch must leave the other one alone.
    other.stop();
    drop(other);
    assert_eq!(other_stopped.try_recv(), Ok(()));
    assert!(other_stopped.try_recv().is_err());
    assert!(stopped.try_recv().is_err());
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
    assert_eq!(stopped.try_recv(), Ok(()));
    assert!(stopped.try_recv().is_err());
    assert!(!sink.position(fix));
}
