//! Places where a test can step into the middle of the app's work: make a
//! task fail, or change something between two lines. A built app has none of
//! it: there `seam!` is nothing at all.

/// Marks such a place. `whose` says whose work goes on there (a path), so a
/// test only steps into its own.
#[cfg(test)]
macro_rules! seam {
    ($name:literal, $whose:expr) => {
        $crate::seam::testing::reached($name, &$whose.to_string())
    };
}

#[cfg(not(test))]
macro_rules! seam {
    ($name:literal, $whose:expr) => {};
}

#[cfg(test)]
pub(crate) mod testing {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;

    use parking_lot::Mutex;

    type Step = Arc<dyn Fn(&str) + Send + Sync>;

    static STEPS: Mutex<Vec<(u64, &str, String, Step)>> = Mutex::new(Vec::new());

    /// Steps out again when it goes.
    #[must_use]
    pub struct Stepping(u64);

    impl Drop for Stepping {
        fn drop(&mut self) {
            STEPS.lock().retain(|s| s.0 != self.0);
        }
    }

    /// Runs `step` whenever the place `name` is reached by work of `whose`
    /// (a part of what the place says, such as a test's own folder). The
    /// step is told all the place says.
    pub fn at(
        name: &'static str,
        whose: impl ToString,
        step: impl Fn(&str) + Send + Sync + 'static,
    ) -> Stepping {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let entry = (id, name, whose.to_string(), Arc::new(step) as Step);
        STEPS.lock().push(entry);
        Stepping(id)
    }

    pub fn reached(name: &str, whose: &str) {
        // Run without the lock: a step may panic, or reach another place.
        let steps: Vec<Step> = STEPS
            .lock()
            .iter()
            .filter(|s| s.1 == name && whose.contains(&s.2))
            .map(|s| Arc::clone(&s.3))
            .collect();
        for step in steps {
            step(whose);
        }
    }
}
