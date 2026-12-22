//! Exchange rate fetching (requires "fetch" feature)
//!
//! This module provides async functions to fetch exchange rates from external APIs.
//! It's gated behind the "fetch" feature to keep numr-core WASM-compatible by default.

use crate::error::RateError;
use crate::types::{Currency, CURRENCIES};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

pub const DEFAULT_FIAT_RATES_URL: &str = "https://open.er-api.com/v6/latest/USD";
pub const DEFAULT_CRYPTO_RATES_URL: &str = "https://api.coingecko.com/api/v3/simple/price";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchConfig {
    pub fiat_rates_url: String,
    /// Optional second fiat source, contacted only when `fiat_rates_url` fails.
    /// It must return the same `{ "rates": { ... } }` shape as the primary source.
    /// `None` (the default) disables the fallback; no other host is contacted.
    pub fiat_rates_fallback_url: Option<String>,
    pub crypto_rates_url: String,
    pub coingecko_api_key: Option<String>,
    /// CoinGecko ids of cryptocurrencies configured on the engine, by code
    /// (`HYPE` -> `hyperliquid`). Built-in ones need no entry.
    pub extra_coingecko_ids: BTreeMap<String, String>,
}

impl Default for FetchConfig {
    fn default() -> Self {
        Self {
            fiat_rates_url: DEFAULT_FIAT_RATES_URL.to_string(),
            fiat_rates_fallback_url: None,
            crypto_rates_url: DEFAULT_CRYPTO_RATES_URL.to_string(),
            coingecko_api_key: None,
            extra_coingecko_ids: BTreeMap::new(),
        }
    }
}

impl FetchConfig {
    /// Clean up user-supplied settings: values are trimmed and a blank one means "not
    /// set", so an emptied key in `config.toml` never produces a bogus request.
    #[must_use]
    pub fn normalized(self) -> Self {
        let set = |value: String| Some(value.trim().to_string()).filter(|v| !v.is_empty());
        let defaults = Self::default();
        Self {
            fiat_rates_url: set(self.fiat_rates_url).unwrap_or(defaults.fiat_rates_url),
            fiat_rates_fallback_url: self.fiat_rates_fallback_url.and_then(set),
            crypto_rates_url: set(self.crypto_rates_url).unwrap_or(defaults.crypto_rates_url),
            coingecko_api_key: self.coingecko_api_key.and_then(set),
            extra_coingecko_ids: self.extra_coingecko_ids,
        }
    }
}

/// The `[api]` section of the native `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiConfig {
    pub fiat_rates_url: String,
    /// See [`FetchConfig::fiat_rates_fallback_url`]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fiat_rates_fallback_url: Option<String>,
    pub crypto_rates_url: String,
    pub keys: ApiKeys,
}

/// API keys for premium services
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApiKeys {
    pub coingecko_api_key: Option<String>,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            fiat_rates_url: DEFAULT_FIAT_RATES_URL.to_string(),
            fiat_rates_fallback_url: None,
            crypto_rates_url: DEFAULT_CRYPTO_RATES_URL.to_string(),
            keys: ApiKeys::default(),
        }
    }
}

impl From<ApiConfig> for FetchConfig {
    fn from(api: ApiConfig) -> Self {
        Self {
            fiat_rates_url: api.fiat_rates_url,
            fiat_rates_fallback_url: api.fiat_rates_fallback_url,
            crypto_rates_url: api.crypto_rates_url,
            coingecko_api_key: api.keys.coingecko_api_key,
            extra_coingecko_ids: BTreeMap::new(),
        }
        .normalized()
    }
}

#[derive(Deserialize)]
struct FiatRatesResponse {
    rates: HashMap<String, Decimal>,
}

/// CoinGecko returns: { "bitcoin": { "usd": 92000 }, "ethereum": { "usd": 3000 }, ... }
type CryptoPricesResponse = HashMap<String, CryptoPrice>;

#[derive(Deserialize)]
struct CryptoPrice {
    #[serde(default)]
    usd: Option<Decimal>,
}

/// Result of a rate fetch, including any partial-failure warnings
pub struct FetchResult {
    pub rates: HashMap<String, Decimal>,
    /// Warning message if some rates (e.g., crypto) failed to fetch
    pub warning: Option<String>,
}

/// Fetch exchange rates from multiple sources.
/// Returns rates as HashMap where key is currency code (e.g., "EUR", "BTC").
/// - Fiat rates: "1 USD = X units" (e.g., EUR -> 0.92)
/// - Crypto rates: "1 TOKEN = X USD" (e.g., BTC -> 92000, ETH -> 3000)
pub async fn fetch_rates() -> Result<FetchResult, RateError> {
    fetch_rates_with_config(&FetchConfig::default()).await
}

/// Fetch exchange rates using custom API endpoints and optional credentials.
pub async fn fetch_rates_with_config(config: &FetchConfig) -> Result<FetchResult, RateError> {
    let client = reqwest::Client::builder()
        .user_agent("numr")
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| RateError::Network(format!("failed to build HTTP client: {e}")))?;
    let (fiat_result, crypto_result) = tokio::join!(
        fetch_fiat_rates_with_fallback(&client, config),
        fetch_crypto_prices(&client, config)
    );
    let (mut rates, mut warnings) = fiat_result?;

    // Fiat quotes use the inverse convention. Never accept a crypto price
    // from that endpoint, even when the crypto request fails.
    rates.retain(|code, _| {
        !config.extra_coingecko_ids.contains_key(code)
            && !Currency::from_code(code).is_some_and(|c| c.is_crypto())
    });
    match crypto_result {
        Ok(crypto_rates) => rates.extend(crypto_rates),
        Err(e) => warnings.push(format!("crypto rates unavailable: {e}")),
    }

    let warning = (!warnings.is_empty()).then(|| warnings.join("; "));
    Ok(FetchResult { rates, warning })
}

/// Fiat rates from the primary URL, or from the opt-in fallback URL when the
/// primary fails. Using the fallback adds a warning, since it may cover fewer
/// currencies than the primary. Without a configured fallback, the primary
/// error is returned unchanged.
async fn fetch_fiat_rates_with_fallback(
    client: &reqwest::Client,
    config: &FetchConfig,
) -> Result<(HashMap<String, Decimal>, Vec<String>), RateError> {
    let primary_error = match fetch_fiat_rates(client, &config.fiat_rates_url).await {
        Ok(rates) => return Ok((rates, Vec::new())),
        Err(e) => e,
    };
    let Some(fallback_url) = config.fiat_rates_fallback_url.as_deref() else {
        return Err(primary_error);
    };
    match fetch_fiat_rates(client, fallback_url).await {
        Ok(rates) => Ok((
            rates,
            vec![format!("fiat rates from fallback source ({primary_error})")],
        )),
        Err(_) => Err(primary_error),
    }
}

async fn fetch_fiat_rates(
    client: &reqwest::Client,
    url: &str,
) -> Result<HashMap<String, Decimal>, RateError> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| RateError::Network(format!("failed to fetch fiat rates: {e}")))?;
    check_status(response.status(), "fiat rates API")?;
    let data: FiatRatesResponse = response
        .json()
        .await
        .map_err(|e| RateError::Response(format!("failed to parse fiat rates: {e}")))?;
    if data.rates.is_empty() {
        return Err(RateError::Response(
            "fiat rates API returned no rates".to_string(),
        ));
    }
    Ok(data.rates)
}

async fn fetch_crypto_prices(
    client: &reqwest::Client,
    config: &FetchConfig,
) -> Result<HashMap<String, Decimal>, RateError> {
    // Built-in crypto ids from the registry, then the configured ones
    let crypto_currencies: Vec<(&str, &str)> = CURRENCIES
        .iter()
        .filter(|d| d.is_crypto)
        .filter_map(|d| d.coingecko_id.map(|id| (id, d.code)))
        .chain(
            config
                .extra_coingecko_ids
                .iter()
                .map(|(code, id)| (id.as_str(), code.as_str())),
        )
        .collect();

    if crypto_currencies.is_empty() {
        return Ok(HashMap::new());
    }

    let ids: Vec<&str> = crypto_currencies.iter().map(|(id, _)| *id).collect();
    let response = build_crypto_prices_request(client, config, &ids)
        .send()
        .await
        .map_err(|e| RateError::Network(format!("failed to fetch crypto prices: {e}")))?;
    check_status(response.status(), "crypto prices API")?;
    let text = response
        .text()
        .await
        .map_err(|e| RateError::Response(format!("failed to read crypto response: {e}")))?;
    let data: CryptoPricesResponse = serde_json::from_str(&text)
        .map_err(|e| RateError::Response(format!("failed to parse crypto prices: {e}")))?;

    let mut rates = HashMap::new();
    for (coingecko_id, code) in &crypto_currencies {
        if let Some(price) = data.get(*coingecko_id) {
            if let Some(usd) = price.usd {
                rates.insert(code.to_ascii_uppercase(), usd);
            }
        }
    }

    if rates.is_empty() {
        return Err(RateError::Response(
            "crypto prices API returned no usable prices".to_string(),
        ));
    }

    Ok(rates)
}

fn check_status(status: reqwest::StatusCode, provider: &str) -> Result<(), RateError> {
    if status.is_success() {
        Ok(())
    } else {
        Err(RateError::Response(format!(
            "{provider} returned HTTP {status}"
        )))
    }
}

fn build_crypto_prices_request(
    client: &reqwest::Client,
    config: &FetchConfig,
    ids: &[&str],
) -> reqwest::RequestBuilder {
    let mut request = client
        .get(&config.crypto_rates_url)
        .query(&[("ids", ids.join(",")), ("vs_currencies", "usd".to_string())]);

    if let Some(api_key) = config.coingecko_api_key.as_deref() {
        if let Some(header_name) = coingecko_api_key_header(&config.crypto_rates_url) {
            request = request.header(header_name, api_key);
        }
    }

    request
}

fn coingecko_api_key_header(url: &str) -> Option<&'static str> {
    let url = reqwest::Url::parse(url).ok()?;

    match url.host_str() {
        Some("api.coingecko.com") => Some("x-cg-demo-api-key"),
        Some("pro-api.coingecko.com") => Some("x-cg-pro-api-key"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal::Decimal;
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::str::FromStr;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    fn request_query(request: &reqwest::Request) -> HashMap<String, String> {
        request
            .url()
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect()
    }

    #[test]
    fn test_fetch_config_defaults_match_public_constants() {
        let config = FetchConfig::default();
        assert_eq!(config.fiat_rates_url, DEFAULT_FIAT_RATES_URL);
        assert!(
            config.fiat_rates_fallback_url.is_none(),
            "fiat fallback must be opt-in"
        );
        assert_eq!(config.crypto_rates_url, DEFAULT_CRYPTO_RATES_URL);
        assert!(config.coingecko_api_key.is_none());
    }

    /// Minimal single-threaded HTTP stub: answers every request with the given
    /// status and body, and counts how many requests it received.
    struct StubServer {
        url: String,
        hits: Arc<AtomicUsize>,
    }

    impl StubServer {
        fn start(status: &'static str, body: &'static str) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/rates", listener.local_addr().unwrap());
            let hits = Arc::new(AtomicUsize::new(0));
            let counter = Arc::clone(&hits);
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { break };
                    counter.fetch_add(1, Ordering::SeqCst);
                    let mut buf = [0u8; 4096];
                    let _ = stream.read(&mut buf);
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                }
            });
            Self { url, hits }
        }

        fn hits(&self) -> usize {
            self.hits.load(Ordering::SeqCst)
        }
    }

    fn fiat_config(primary: &str, fallback: Option<&str>) -> FetchConfig {
        FetchConfig {
            fiat_rates_url: primary.to_string(),
            fiat_rates_fallback_url: fallback.map(str::to_string),
            ..FetchConfig::default()
        }
    }

    #[tokio::test]
    async fn fiat_fallback_is_off_by_default_and_contacts_no_second_host() {
        let primary = StubServer::start("503 Service Unavailable", "");
        let other = StubServer::start("200 OK", r#"{"rates":{"EUR":0.92}}"#);
        let client = reqwest::Client::new();

        let config = fiat_config(
            &primary.url,
            FetchConfig::default().fiat_rates_fallback_url.as_deref(),
        );
        let error = fetch_fiat_rates_with_fallback(&client, &config)
            .await
            .unwrap_err()
            .to_string();

        assert!(error.contains("HTTP 503"), "{error}");
        assert_eq!(primary.hits(), 1);
        assert_eq!(
            other.hits(),
            0,
            "no fallback host may be contacted unless configured"
        );
    }

    #[tokio::test]
    async fn fiat_fallback_is_not_contacted_when_primary_succeeds() {
        let primary = StubServer::start("200 OK", r#"{"rates":{"EUR":0.92,"RUB":92}}"#);
        let fallback = StubServer::start("200 OK", r#"{"rates":{"EUR":0.95}}"#);
        let client = reqwest::Client::new();

        let (rates, warnings) = fetch_fiat_rates_with_fallback(
            &client,
            &fiat_config(&primary.url, Some(&fallback.url)),
        )
        .await
        .unwrap();

        assert_eq!(rates.get("EUR"), Some(&Decimal::from_str("0.92").unwrap()));
        assert_eq!(rates.get("RUB"), Some(&Decimal::from(92)));
        assert!(warnings.is_empty());
        assert_eq!(fallback.hits(), 0);
    }

    #[tokio::test]
    async fn failed_crypto_fetch_does_not_import_inverse_fiat_quotes() {
        let fiat = StubServer::start(
            "200 OK",
            r#"{"rates":{"EUR":0.92,"BTC":0.00001,"HYPE":0.02}}"#,
        );
        let crypto = StubServer::start("503 Service Unavailable", "");
        let mut config = fiat_config(&fiat.url, None);
        config.crypto_rates_url = crypto.url.clone();
        config
            .extra_coingecko_ids
            .insert("HYPE".to_string(), "hyperliquid".to_string());
        let result = fetch_rates_with_config(&config).await.unwrap();
        assert!(result.rates.contains_key("EUR"));
        assert!(!result.rates.contains_key("BTC"));
        assert!(!result.rates.contains_key("HYPE"));
        assert!(result.warning.unwrap().contains("crypto rates unavailable"));
    }

    #[tokio::test]
    async fn fiat_fallback_is_used_when_enabled_and_primary_fails() {
        let primary = StubServer::start("503 Service Unavailable", "");
        let fallback = StubServer::start("200 OK", r#"{"rates":{"EUR":0.92,"GBP":0.79}}"#);
        let client = reqwest::Client::new();

        let (rates, warnings) = fetch_fiat_rates_with_fallback(
            &client,
            &fiat_config(&primary.url, Some(&fallback.url)),
        )
        .await
        .unwrap();

        assert_eq!(rates.get("EUR"), Some(&Decimal::from_str("0.92").unwrap()));
        assert_eq!(rates.get("GBP"), Some(&Decimal::from_str("0.79").unwrap()));
        assert_eq!(primary.hits(), 1);
        assert_eq!(fallback.hits(), 1);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("fallback source"), "{}", warnings[0]);
        assert!(warnings[0].contains("HTTP 503"), "{}", warnings[0]);
    }

    #[tokio::test]
    async fn fiat_fallback_with_narrower_coverage_omits_missing_currencies() {
        // The fallback source knows EUR but not RUB; RUB must be absent, not invented.
        let primary = StubServer::start("500 Internal Server Error", "");
        let fallback = StubServer::start("200 OK", r#"{"rates":{"EUR":0.92}}"#);
        let client = reqwest::Client::new();

        let (rates, warnings) = fetch_fiat_rates_with_fallback(
            &client,
            &fiat_config(&primary.url, Some(&fallback.url)),
        )
        .await
        .unwrap();

        assert_eq!(rates.get("EUR"), Some(&Decimal::from_str("0.92").unwrap()));
        assert_eq!(rates.get("RUB"), None);
        assert_eq!(rates.len(), 1);
        assert_eq!(warnings.len(), 1, "a warning must flag the narrower source");
    }

    #[tokio::test]
    async fn fiat_fallback_failure_reports_primary_error() {
        let primary = StubServer::start("503 Service Unavailable", "");
        let fallback = StubServer::start("200 OK", r#"{"rates":{}}"#);
        let client = reqwest::Client::new();

        let error = fetch_fiat_rates_with_fallback(
            &client,
            &fiat_config(&primary.url, Some(&fallback.url)),
        )
        .await
        .unwrap_err()
        .to_string();

        assert!(error.contains("HTTP 503"), "{error}");
        assert_eq!(primary.hits(), 1);
        assert_eq!(fallback.hits(), 1);

        // Unreachable fallback host behaves the same way.
        let error = fetch_fiat_rates_with_fallback(
            &client,
            &fiat_config(&primary.url, Some("http://127.0.0.1:9/fallback")),
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(error.contains("HTTP 503"), "{error}");
    }

    #[test]
    fn rate_limit_errors_are_concise() {
        let error = check_status(reqwest::StatusCode::TOO_MANY_REQUESTS, "crypto prices API")
            .unwrap_err()
            .to_string();
        assert_eq!(
            error,
            "invalid rate response: crypto prices API returned HTTP 429 Too Many Requests"
        );
        assert!(!error.contains("url"));
    }

    #[test]
    fn test_fiat_rates_response_parsing() {
        let json = r#"{"rates":{"EUR":0.92,"GBP":0.79,"JPY":149.5,"RUB":92}}"#;
        let response: FiatRatesResponse = serde_json::from_str(json).unwrap();

        assert_eq!(
            response.rates.get("EUR"),
            Some(&Decimal::from_str("0.92").unwrap())
        );
        assert_eq!(
            response.rates.get("GBP"),
            Some(&Decimal::from_str("0.79").unwrap())
        );
        assert_eq!(
            response.rates.get("JPY"),
            Some(&Decimal::from_str("149.5").unwrap())
        );
        assert_eq!(response.rates.get("RUB"), Some(&Decimal::from(92)));
    }

    #[test]
    fn test_crypto_prices_response_parsing() {
        let json = r#"{"bitcoin":{"usd":95000},"ethereum":{"usd":3000},"solana":{"usd":140}}"#;
        let response: CryptoPricesResponse = serde_json::from_str(json).unwrap();

        assert_eq!(
            response.get("bitcoin").unwrap().usd,
            Some(Decimal::from(95000))
        );
        assert_eq!(
            response.get("ethereum").unwrap().usd,
            Some(Decimal::from(3000))
        );
        assert_eq!(
            response.get("solana").unwrap().usd,
            Some(Decimal::from(140))
        );
    }

    #[test]
    fn test_crypto_prices_missing_usd() {
        // CoinGecko may return empty objects for some tokens
        let json = r#"{"bitcoin":{"usd":95000},"unknown_token":{}}"#;
        let response: CryptoPricesResponse = serde_json::from_str(json).unwrap();

        assert_eq!(
            response.get("bitcoin").unwrap().usd,
            Some(Decimal::from(95000))
        );
        assert_eq!(response.get("unknown_token").unwrap().usd, None);
    }

    #[test]
    fn test_crypto_currencies_have_coingecko_ids() {
        // Verify that crypto currencies have CoinGecko IDs for fetching
        let crypto_currencies: Vec<_> = CURRENCIES
            .iter()
            .filter(|d| d.is_crypto)
            .filter_map(|d| d.coingecko_id.map(|id| (id, d.code)))
            .collect();

        // Should have at least BTC, ETH, SOL
        assert!(
            crypto_currencies.len() >= 3,
            "Expected at least 3 crypto currencies with CoinGecko IDs, got {}",
            crypto_currencies.len()
        );

        let ids: Vec<&str> = crypto_currencies.iter().map(|(id, _)| *id).collect();
        assert!(ids.contains(&"bitcoin"));
        assert!(ids.contains(&"ethereum"));
        assert!(ids.contains(&"solana"));
    }

    #[test]
    fn test_empty_fiat_rates_response() {
        let json = r#"{"rates":{}}"#;
        let response: FiatRatesResponse = serde_json::from_str(json).unwrap();
        assert!(response.rates.is_empty());
    }

    #[test]
    fn test_empty_crypto_prices_response() {
        let json = r#"{}"#;
        let response: CryptoPricesResponse = serde_json::from_str(json).unwrap();
        assert!(response.is_empty());
    }

    #[test]
    fn test_coingecko_api_key_header_detection() {
        assert_eq!(
            coingecko_api_key_header("https://api.coingecko.com/api/v3/simple/price"),
            Some("x-cg-demo-api-key")
        );
        assert_eq!(
            coingecko_api_key_header("https://pro-api.coingecko.com/api/v3/simple/price"),
            Some("x-cg-pro-api-key")
        );
        assert_eq!(
            coingecko_api_key_header("https://example.com/api/v3/simple/price"),
            None
        );
    }

    #[test]
    fn test_build_crypto_prices_request_adds_query_params() {
        let client = reqwest::Client::new();
        let request = build_crypto_prices_request(&client, &FetchConfig::default(), &["bitcoin"])
            .build()
            .unwrap();

        let query = request_query(&request);
        assert_eq!(query.get("ids").map(String::as_str), Some("bitcoin"));
        assert_eq!(query.get("vs_currencies").map(String::as_str), Some("usd"));
    }

    #[test]
    fn test_build_crypto_prices_request_uses_demo_api_key_header() {
        let client = reqwest::Client::new();
        let config = FetchConfig {
            coingecko_api_key: Some("demo-key".to_string()),
            ..FetchConfig::default()
        };
        let request = build_crypto_prices_request(&client, &config, &["bitcoin"])
            .build()
            .unwrap();

        assert_eq!(
            request
                .headers()
                .get("x-cg-demo-api-key")
                .and_then(|value| value.to_str().ok()),
            Some("demo-key")
        );
    }

    #[test]
    fn test_build_crypto_prices_request_uses_pro_api_key_header() {
        let client = reqwest::Client::new();
        let config = FetchConfig {
            crypto_rates_url: "https://pro-api.coingecko.com/api/v3/simple/price".to_string(),
            coingecko_api_key: Some("pro-key".to_string()),
            ..FetchConfig::default()
        };
        let request = build_crypto_prices_request(&client, &config, &["bitcoin"])
            .build()
            .unwrap();

        assert_eq!(
            request
                .headers()
                .get("x-cg-pro-api-key")
                .and_then(|value| value.to_str().ok()),
            Some("pro-key")
        );
    }

    #[test]
    fn test_build_crypto_prices_request_skips_api_key_for_non_coingecko_url() {
        let client = reqwest::Client::new();
        let config = FetchConfig {
            crypto_rates_url: "https://example.com/simple/price".to_string(),
            coingecko_api_key: Some("proxy-key".to_string()),
            ..FetchConfig::default()
        };
        let request = build_crypto_prices_request(&client, &config, &["bitcoin"])
            .build()
            .unwrap();

        assert!(request.headers().get("x-cg-demo-api-key").is_none());
        assert!(request.headers().get("x-cg-pro-api-key").is_none());
    }
}
