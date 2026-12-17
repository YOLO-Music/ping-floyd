//! The handle that keeps a capture running.

/// Keeps a capture running; dropping it stops the capture and releases the device.
#[must_use = "dropping it stops the capture"]
pub struct Running {
    stop: Vec<Box<dyn FnOnce() + Send>>,
}

impl Running {
    /// A capture that runs until `stop` is called (on drop).
    pub(crate) fn new(stop: impl FnOnce() + Send + 'static) -> Self {
        Self {
            stop: vec![Box::new(stop)],
        }
    }

    /// Also runs `f` after the platform's stop.
    pub(crate) fn then(mut self, f: impl FnOnce() + Send + 'static) -> Self {
        self.stop.push(Box::new(f));
        self
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        for stop in self.stop.drain(..) {
            stop();
        }
    }
}

impl std::fmt::Debug for Running {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Running")
    }
}
