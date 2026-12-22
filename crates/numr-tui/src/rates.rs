//! Background exchange-rate refreshes.

use crate::app::{App, FetchStatus};
use numr_core::{FetchConfig, FetchResult};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};

/// A single long-lived exchange-rate worker.
///
/// Repeated refresh keys while a request is active are coalesced by `request`,
/// so the TUI never accumulates runtimes or overlapping HTTP requests.
pub struct RateFetcher {
    request_tx: SyncSender<FetchConfig>,
    result_rx: Receiver<Result<FetchResult, String>>,
}

impl RateFetcher {
    pub fn new() -> Self {
        let (request_tx, request_rx) = mpsc::sync_channel::<FetchConfig>(1);
        let (result_tx, result_rx) = mpsc::channel();

        let _ = std::thread::Builder::new()
            .name("numr-rates".to_string())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ =
                            result_tx.send(Err(format!("Failed to create async runtime: {error}")));
                        return;
                    }
                };

                while let Ok(fetch_config) = request_rx.recv() {
                    let result =
                        runtime.block_on(numr_core::fetch_rates_with_config(&fetch_config));
                    let result = result.map_err(|error| error.to_string());
                    if result_tx.send(result).is_err() {
                        break;
                    }
                }
            });

        Self {
            request_tx,
            result_rx,
        }
    }

    pub fn request(&self, app: &mut App) {
        if app.fetch_status == FetchStatus::Fetching {
            return;
        }

        match self.request_tx.try_send(app.fetch_config()) {
            Ok(()) | Err(TrySendError::Full(_)) => {
                app.fetch_status = FetchStatus::Fetching;
                app.fetch_start = Some(std::time::Instant::now());
            }
            Err(TrySendError::Disconnected(_)) => {
                app.update_rates(Err("Rate service is unavailable".to_string()));
            }
        }
    }

    pub fn try_complete(&self, app: &mut App) -> bool {
        match self.result_rx.try_recv() {
            Ok(result) => {
                app.update_rates(result);
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                if app.fetch_status == FetchStatus::Fetching {
                    app.update_rates(Err("Rate service stopped unexpectedly".to_string()));
                    true
                } else {
                    false
                }
            }
        }
    }
}

impl Default for RateFetcher {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_rate_requests_are_coalesced_while_fetching() {
        let (request_tx, request_rx) = mpsc::sync_channel(1);
        let (_result_tx, result_rx) = mpsc::channel();
        let fetcher = RateFetcher {
            request_tx,
            result_rx,
        };
        let mut app = App::default();

        fetcher.request(&mut app);
        assert_eq!(app.fetch_status, FetchStatus::Fetching);
        assert!(request_rx.try_recv().is_ok());

        fetcher.request(&mut app);
        assert!(matches!(request_rx.try_recv(), Err(TryRecvError::Empty)));
    }
}
