//! Health use case: what the manager reports about itself without touching GPU, disk or
//! network (FR-BE-CFG-5).

use std::convert::Infallible;

/// Facts about the running build, supplied by the composition root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildInfo {
    /// Manager version (`CARGO_PKG_VERSION`).
    pub version: String,
    /// Git commit the manager was built from, or `"unknown"`.
    pub commit: String,
}

/// Result of [`GetHealth::execute`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Health {
    /// Manager version.
    pub version: String,
    /// Git commit the manager was built from.
    pub commit: String,
}

/// Reports the manager's own health. It never fails and never does I/O.
#[derive(Debug, Clone)]
pub struct GetHealth {
    build: BuildInfo,
}

impl GetHealth {
    /// Creates the use case for the given build.
    pub fn new(build: BuildInfo) -> Self {
        Self { build }
    }

    /// Returns the current health.
    pub async fn execute(&self) -> Result<Health, Infallible> {
        Ok(Health {
            version: self.build.version.clone(),
            commit: self.build.commit.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use super::*;

    /// Polls a future that never suspends; panics if it does.
    fn run_ready<F: Future>(future: F) -> F::Output {
        let mut future = pin!(future);
        let mut context = Context::from_waker(Waker::noop());
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("future was expected to complete without suspending"),
        }
    }

    fn build() -> BuildInfo {
        BuildInfo {
            version: "1.2.3".to_owned(),
            commit: "abc1234".to_owned(),
        }
    }

    #[test]
    fn reports_the_build_it_was_given() {
        let use_case = GetHealth::new(build());
        let health = run_ready(use_case.execute()).unwrap();
        assert_eq!(
            health,
            Health {
                version: "1.2.3".to_owned(),
                commit: "abc1234".to_owned(),
            }
        );
    }

    #[test]
    fn can_run_repeatedly_and_be_cloned() {
        let use_case = GetHealth::new(build());
        let copy = use_case.clone();
        assert_eq!(
            run_ready(use_case.execute()).unwrap(),
            run_ready(copy.execute()).unwrap()
        );
        assert_eq!(build(), build());
        assert!(format!("{use_case:?}").contains("1.2.3"));
    }
}
