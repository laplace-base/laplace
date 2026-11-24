//! The channel between the frontend and the backend of a lapp: the window subscribes to the messages
//! of the backend (`laplace:lapp/front`), and sends its own to `front-handler.on-message`.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Where the messages of a backend go: the channel of the subscribed window, or a test receiver.
pub type Subscriber = Box<dyn Fn(Vec<u8>) -> Result<(), String> + Send + Sync>;

/// The subscriber of a lapp, one as its window is: shared by the registry, which sets it, and the
/// instance of the backend, which sends through it.
#[derive(Clone, Default)]
pub struct FrontSlot(Arc<Mutex<Option<Subscriber>>>);

impl fmt::Debug for FrontSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("FrontSlot").field(&self.is_subscribed()).finish()
    }
}

impl FrontSlot {
    fn lock(&self) -> MutexGuard<'_, Option<Subscriber>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Subscribes `subscriber` instead of the one before, if any: a reloaded window subscribes anew.
    pub fn set(&self, subscriber: Subscriber) {
        *self.lock() = Some(subscriber);
    }

    pub fn is_subscribed(&self) -> bool {
        self.lock().is_some()
    }

    /// Sends `message` to the subscriber; a delivery that fails — the window is gone — unsubscribes it.
    pub fn send(&self, message: Vec<u8>) -> Result<(), String> {
        let mut slot = self.lock();
        let subscriber = slot.as_ref().ok_or("no client")?;

        subscriber(message).map_err(|err| {
            *slot = None;
            format!("the client is gone: {err}")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_delivery_unsubscribes() {
        let slot = FrontSlot::default();
        assert_eq!(slot.send(b"lost".to_vec()), Err("no client".into()));

        let received = Arc::new(Mutex::new(Vec::new()));
        let sink = received.clone();
        slot.set(Box::new(move |message| {
            sink.lock().unwrap().push(message);
            Ok(())
        }));
        assert_eq!(slot.send(b"one".to_vec()), Ok(()));
        assert_eq!(*received.lock().unwrap(), [b"one".to_vec()]);

        slot.set(Box::new(|_| Err("closed".into())));
        assert!(slot.send(b"two".to_vec()).unwrap_err().contains("closed"));
        assert!(!slot.is_subscribed());
        assert_eq!(slot.send(b"three".to_vec()), Err("no client".into()));
    }
}
