//! Provider-independent exchange-rate refresh policy for native adapters.
//!
//! The policy is pure: it never reads the clock, performs I/O or touches an
//! [`Engine`](crate::Engine). Adapters measure ages, detect which kinds of rates
//! a document needs, and schedule fetches; the policy only answers whether a
//! refresh is due and when to look again.

use std::time::Duration;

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
    #[must_use]
    pub fn max_age(&self, needs: RateNeeds) -> Option<Duration> {
        match (needs.fiat, needs.crypto) {
            (_, true) => Some(self.crypto_max_age.min(self.fiat_max_age)),
            (true, false) => Some(self.fiat_max_age),
            (false, false) => None,
        }
    }

    /// Whether to fetch now. `rates_age` is None when no live rates are loaded;
    /// `since_failure` is the time since the last failed fetch, if any.
    #[must_use]
    pub fn is_due(
        &self,
        needs: RateNeeds,
        rates_age: Option<Duration>,
        since_failure: Option<Duration>,
    ) -> bool {
        self.next_check(needs, rates_age, since_failure) == Some(Duration::ZERO)
    }

    /// A missing family is a failed attempt, not a refresh. The snapshot age
    /// also preserves the retry delay when a partial file is loaded on restart.
    #[must_use]
    pub fn next_check_for_snapshot(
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
    #[must_use]
    pub fn next_check(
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

#[cfg(test)]
mod tests {
    use super::*;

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
