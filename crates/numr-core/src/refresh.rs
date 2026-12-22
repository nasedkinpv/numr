//! Provider-independent exchange-rate refresh rules for native adapters.
//!
//! [`RefreshPolicy`] is pure: it never reads the clock, performs I/O or touches an
//! [`Engine`]. [`RefreshState`] remembers when rates arrived or failed to and applies
//! the policy to an engine. Adapters only schedule and perform the fetches.

use crate::Engine;
use std::time::{Duration, Instant};

/// Which kinds of exchange rates a document needs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RateNeeds {
    pub fiat: bool,
    pub crypto: bool,
}

impl RateNeeds {
    pub const ALL: Self = Self {
        fiat: true,
        crypto: true,
    };

    #[must_use]
    pub fn covers(self, needs: Self) -> bool {
        (!needs.fiat || self.fiat) && (!needs.crypto || self.crypto)
    }

    pub(crate) fn include(&mut self, currency: crate::Currency) {
        if currency.is_crypto() {
            self.crypto = true;
        } else {
            self.fiat = true;
        }
    }

    pub const NONE: Self = Self {
        fiat: false,
        crypto: false,
    };

    #[must_use]
    pub fn any(self) -> bool {
        self.fiat || self.crypto
    }

    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self {
            fiat: self.fiat || other.fiat,
            crypto: self.crypto || other.crypto,
        }
    }
}

/// How old rates may get before a document that needs them refreshes them.
///
/// Fiat sources publish roughly daily while crypto prices move by the minute,
/// so each kind has its own maximum age. Both kinds are fetched together, so a
/// document that needs crypto refreshes at the crypto age.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshPolicy {
    pub fiat_max_age: Duration,
    pub crypto_max_age: Duration,
    /// Pause after a failed fetch, so an offline session does not retry on every input
    pub retry_after_failure: Duration,
}

impl Default for RefreshPolicy {
    fn default() -> Self {
        Self {
            fiat_max_age: Duration::from_secs(60 * 60),
            crypto_max_age: Duration::from_secs(10 * 60),
            retry_after_failure: Duration::from_secs(60),
        }
    }
}

impl RefreshPolicy {
    /// Maximum age of the rates for these needs; None when no rates are needed.
    fn max_age(&self, needs: RateNeeds) -> Option<Duration> {
        match (needs.fiat, needs.crypto) {
            (_, true) => Some(self.crypto_max_age.min(self.fiat_max_age)),
            (true, false) => Some(self.fiat_max_age),
            (false, false) => None,
        }
    }

    /// A missing family is a failed attempt, not a refresh. The snapshot age
    /// also preserves the retry delay when a partial file is loaded on restart.
    fn next_check_for_snapshot(
        &self,
        needs: RateNeeds,
        snapshot: RateNeeds,
        age: Option<Duration>,
        since_failure: Option<Duration>,
    ) -> Option<Duration> {
        if snapshot.covers(needs) {
            self.next_check(needs, age, since_failure)
        } else {
            self.next_check(needs, None, since_failure.into_iter().chain(age).min())
        }
    }

    /// Time until a refresh becomes due, or None when these needs never require one.
    /// `rates_age` is None when no live rates are loaded; `since_failure` is the time
    /// since the last failed fetch, if any.
    fn next_check(
        &self,
        needs: RateNeeds,
        rates_age: Option<Duration>,
        since_failure: Option<Duration>,
    ) -> Option<Duration> {
        let max_age = self.max_age(needs)?;
        let until_stale = rates_age.map_or(Duration::ZERO, |age| max_age.saturating_sub(age));
        let until_retry = since_failure.map_or(Duration::ZERO, |since| {
            self.retry_after_failure.saturating_sub(since)
        });
        Some(until_stale.max(until_retry))
    }
}

/// When live rates last arrived and when a fetch last failed.
#[derive(Debug, Clone, Default)]
pub struct RefreshState {
    pub updated_at: Option<Instant>,
    pub failed_at: Option<Instant>,
}

impl RefreshState {
    /// Start from the age reported by [`Engine::load_rates_from_cache`].
    #[must_use]
    pub fn from_cache_age(age: Option<Duration>) -> Self {
        Self {
            updated_at: age.and_then(|age| Instant::now().checked_sub(age)),
            failed_at: None,
        }
    }

    /// Record rates the engine accepted.
    pub fn succeeded(&mut self) {
        self.updated_at = Some(Instant::now());
        self.failed_at = None;
    }

    /// Record a failed fetch or rejected rates; the loaded rates keep their age.
    pub fn failed(&mut self) {
        self.failed_at = Some(Instant::now());
    }

    /// Age of the loaded live rates.
    #[must_use]
    pub fn age(&self) -> Option<Duration> {
        self.updated_at.map(|at| at.elapsed())
    }

    /// Time until `engine` should get new rates for `needs`, or None if it never should.
    #[must_use]
    pub fn next_check(&self, engine: &Engine, needs: RateNeeds) -> Option<Duration> {
        RefreshPolicy::default().next_check_for_snapshot(
            needs,
            engine.rate_snapshot(),
            self.age(),
            self.failed_at.map(|at| at.elapsed()),
        )
    }

    /// Whether to fetch now.
    #[must_use]
    pub fn is_due(&self, engine: &Engine, needs: RateNeeds) -> bool {
        self.next_check(engine, needs) == Some(Duration::ZERO)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl RefreshPolicy {
        fn is_due(
            &self,
            needs: RateNeeds,
            age: Option<Duration>,
            failure: Option<Duration>,
        ) -> bool {
            self.next_check(needs, age, failure) == Some(Duration::ZERO)
        }
    }

    #[test]
    fn state_tracks_success_failure_and_cache_age() {
        let mut engine = Engine::new();
        let mut state = RefreshState::default();
        assert!(state.is_due(&engine, FIAT));
        state.failed();
        assert!(!state.is_due(&engine, FIAT), "retries are paced");

        let rates = std::collections::HashMap::from([("EUR".to_string(), crate::Decimal::ONE)]);
        engine.apply_raw_rates(&rates).unwrap();
        state.succeeded();
        assert!(state.failed_at.is_none());
        assert!(!state.is_due(&engine, FIAT));

        let stale = RefreshState::from_cache_age(Some(60 * MIN));
        assert!(stale.is_due(&engine, FIAT));
        assert!(!stale.is_due(&engine, RateNeeds::NONE));
    }

    const MIN: Duration = Duration::from_secs(60);
    const FIAT: RateNeeds = RateNeeds {
        fiat: true,
        crypto: false,
    };
    const CRYPTO: RateNeeds = RateNeeds {
        fiat: false,
        crypto: true,
    };

    #[test]
    fn no_needs_never_fetch() {
        let policy = RefreshPolicy::default();
        assert!(!policy.is_due(RateNeeds::NONE, None, None));
        assert_eq!(policy.next_check(RateNeeds::NONE, None, None), None);
    }

    #[test]
    fn fiat_and_crypto_have_their_own_ages() {
        let policy = RefreshPolicy::default();
        assert!(policy.is_due(FIAT, None, None), "no live rates yet");
        assert!(!policy.is_due(FIAT, Some(30 * MIN), None));
        assert!(policy.is_due(FIAT, Some(60 * MIN), None));
        assert!(policy.is_due(CRYPTO, Some(10 * MIN), None));
        assert!(!policy.is_due(CRYPTO, Some(9 * MIN), None));
        assert!(policy.is_due(FIAT.union(CRYPTO), Some(10 * MIN), None));
        assert_eq!(
            policy.next_check(FIAT, Some(45 * MIN), None),
            Some(15 * MIN)
        );
    }

    #[test]
    fn partial_snapshot_retries_only_for_missing_rates() {
        let policy = RefreshPolicy::default();
        let delay =
            |needs, age, failure| policy.next_check_for_snapshot(needs, FIAT, Some(age), failure);
        assert_eq!(delay(FIAT, MIN, None), Some(59 * MIN));
        assert_eq!(delay(CRYPTO, MIN / 2, None), Some(MIN / 2));
        assert_eq!(delay(RateNeeds::ALL, MIN, None), Some(Duration::ZERO));
        assert_eq!(delay(CRYPTO, 2 * MIN, Some(MIN / 2)), Some(MIN / 2));
    }

    #[test]
    fn failures_pause_retries() {
        let policy = RefreshPolicy::default();
        assert!(!policy.is_due(FIAT, None, Some(Duration::from_secs(10))));
        assert_eq!(
            policy.next_check(FIAT, None, Some(Duration::from_secs(10))),
            Some(Duration::from_secs(50))
        );
        assert!(policy.is_due(FIAT, None, Some(MIN)));
    }
}
