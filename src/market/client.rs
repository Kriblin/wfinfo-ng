//! Blocking HTTP client for the warframe.market API.

use std::{
    thread,
    time::{Duration, Instant},
};

use log::warn;
use reqwest::{
    Method, StatusCode,
    blocking::{Client, RequestBuilder},
    header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::config::MarketPlatform;

use super::models::{
    ApiError, Envelope, ItemDetails, ItemStatistics, ItemSummary, NewOrder, Order, OrderPatch,
    PriceHistory, TopOrders,
};

/// Signing in is not available to third-party apps yet: `/auth/signin` is for first-party
/// clients only, and OAuth 2.0 registration is not open. The authenticated calls below take a
/// token from [`MarketClient::set_token`] once OAuth support is added.
pub const API_BASE_URL: &str = "https://api.warframe.market/v2/";
/// Item statistics come from the v1 API (`/v1/items/{slug}/statistics`), as v2 has no price
/// history endpoint. Public and read-only.
const STATISTICS_URL: &str = "https://api.warframe.market/v1/items/";
/// warframe.market asks every client to identify itself with a name, version and contact.
pub const USER_AGENT: &str = concat!(
    "wfinfo-rs/",
    env!("CARGO_PKG_VERSION"),
    " (+",
    env!("CARGO_PKG_REPOSITORY"),
    ")"
);
/// How long to send nothing after warframe.market answered 429 or 509.
const RATE_LIMIT_PAUSE: Duration = Duration::from_secs(10);
/// The public limit is 3 requests per second.
const MIN_REQUEST_INTERVAL: Duration = Duration::from_millis(350);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// Longest piece of an unexpected response body put into an error message.
const ERROR_BODY_LIMIT: usize = 200;

#[derive(Debug, thiserror::Error)]
pub enum MarketError {
    #[error("Not signed in to warframe.market, or the session has expired.")]
    Unauthorized,
    #[error("warframe.market rejected the request: {0}")]
    Api(ApiError),
    #[error("warframe.market is limiting requests. Try again in a moment.")]
    RateLimited,
    #[error("warframe.market answered HTTP {status}: {message}")]
    Http { status: u16, message: String },
    #[error("Could not reach warframe.market: {0}")]
    Transport(String),
    #[error("Unexpected answer from warframe.market: {0}")]
    Parse(String),
}

/// Keeps requests at least `min_interval` apart, and pauses them after the server asked the app
/// to slow down.
#[derive(Debug)]
pub struct Throttle {
    min_interval: Duration,
    last: Option<Instant>,
    paused_until: Option<Instant>,
}

impl Throttle {
    pub fn new(min_interval: Duration) -> Self {
        Self {
            min_interval,
            last: None,
            paused_until: None,
        }
    }

    /// How long a request made at `now` has to wait.
    pub fn delay_at(&self, now: Instant) -> Duration {
        let spacing = self.last.map_or(Duration::ZERO, |last| {
            self.min_interval.saturating_sub(now.duration_since(last))
        });
        let pause = self
            .paused_until
            .map_or(Duration::ZERO, |until| until.saturating_duration_since(now));
        spacing.max(pause)
    }

    /// Sends no request before `now + pause`.
    pub fn back_off(&mut self, now: Instant, pause: Duration) {
        self.paused_until = Some(now + pause);
    }

    fn wait(&mut self) {
        let delay = self.delay_at(Instant::now());
        if !delay.is_zero() {
            thread::sleep(delay);
        }
        self.last = Some(Instant::now());
    }
}

pub struct MarketClient {
    http: Client,
    base_url: String,
    token: Option<String>,
    throttle: Throttle,
}

impl MarketClient {
    /// Prices and orders depend on the platform; `crossplay` adds crossplay-compatible orders
    /// from other platforms.
    pub fn new(platform: MarketPlatform, crossplay: bool) -> Result<Self, MarketError> {
        let http = Client::builder()
            .user_agent(USER_AGENT)
            .default_headers(platform_headers(platform, crossplay))
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|err| MarketError::Transport(err.to_string()))?;
        Ok(Self {
            http,
            base_url: API_BASE_URL.to_string(),
            token: None,
            throttle: Throttle::new(MIN_REQUEST_INTERVAL),
        })
    }

    pub fn set_token(&mut self, token: Option<String>) {
        self.token = token;
    }

    /// Pauses all requests for a while when the server says the app is sending too many.
    fn note_status(&mut self, status: StatusCode) {
        if matches!(status.as_u16(), 429 | 509) {
            warn!("warframe.market is limiting requests; pausing for {RATE_LIMIT_PAUSE:?}");
            self.throttle.back_off(Instant::now(), RATE_LIMIT_PAUSE);
        }
    }

    /// The best sell and buy orders of online users for an item. Needs no sign-in.
    pub fn top_orders(&mut self, slug: &str) -> Result<TopOrders, MarketError> {
        self.request(Method::GET, &format!("orders/item/{slug}/top"), None::<&()>)
    }

    /// Daily trade statistics of the last `days` days. Needs no sign-in.
    pub fn price_history(&mut self, slug: &str, days: usize) -> Result<PriceHistory, MarketError> {
        self.throttle.wait();
        let url = format!("{STATISTICS_URL}{slug}/statistics");
        let response = self
            .http
            .get(&url)
            .header(ACCEPT, "application/json")
            .send()
            .map_err(|err| MarketError::Transport(err.to_string()))?;
        let status = response.status();
        self.note_status(status);
        let text = response
            .text()
            .map_err(|err| MarketError::Transport(err.to_string()))?;
        match status.as_u16() {
            429 | 509 => return Err(MarketError::RateLimited),
            _ if !status.is_success() => return Err(http_error(status, &text)),
            _ => {}
        }
        let statistics: ItemStatistics =
            serde_json::from_str(&text).map_err(|err| MarketError::Parse(err.to_string()))?;
        Ok(PriceHistory::from_statistics(statistics, days))
    }

    /// All orders of the signed-in user, visible and hidden.
    pub fn my_orders(&mut self) -> Result<Vec<Order>, MarketError> {
        self.request(Method::GET, "orders/my", None::<&()>)
    }

    /// Every tradable item, to resolve item ids to names.
    pub fn items(&mut self) -> Result<Vec<ItemSummary>, MarketError> {
        self.request(Method::GET, "items", None::<&()>)
    }

    pub fn item(&mut self, slug: &str) -> Result<ItemDetails, MarketError> {
        self.request(Method::GET, &format!("item/{slug}"), None::<&()>)
    }

    pub fn create_order(&mut self, order: &NewOrder) -> Result<Order, MarketError> {
        self.request(Method::POST, "order", Some(order))
    }

    pub fn update_order(&mut self, id: &str, patch: &OrderPatch) -> Result<Order, MarketError> {
        self.request(Method::PATCH, &format!("order/{id}"), Some(patch))
    }

    pub fn delete_order(&mut self, id: &str) -> Result<(), MarketError> {
        self.request::<Value>(Method::DELETE, &format!("order/{id}"), None::<&()>)
            .map(|_| ())
    }

    fn request<T: DeserializeOwned>(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&impl Serialize>,
    ) -> Result<T, MarketError> {
        self.throttle.wait();
        let url = format!("{}{path}", self.base_url);
        let mut request: RequestBuilder = self
            .http
            .request(method, &url)
            .header(ACCEPT, "application/json");
        if let Some(token) = &self.token {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(body) = body {
            let json =
                serde_json::to_string(body).map_err(|err| MarketError::Parse(err.to_string()))?;
            request = request.header(CONTENT_TYPE, "application/json").body(json);
        }

        let response = request
            .send()
            .map_err(|err| MarketError::Transport(err.to_string()))?;
        let status = response.status();
        self.note_status(status);
        let text = response
            .text()
            .map_err(|err| MarketError::Transport(err.to_string()))?;
        parse_response(status, &text)
    }
}

/// The global `Platform` and `Crossplay` headers. `Crossplay` is left out when false, its default.
fn platform_headers(platform: MarketPlatform, crossplay: bool) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert("Platform", HeaderValue::from_static(platform.api_value()));
    if crossplay {
        headers.insert("Crossplay", HeaderValue::from_static("true"));
    }
    headers
}

/// Turns an HTTP status and body into the envelope's data or a [`MarketError`].
fn parse_response<T: DeserializeOwned>(status: StatusCode, text: &str) -> Result<T, MarketError> {
    match status.as_u16() {
        401 => return Err(MarketError::Unauthorized),
        429 | 509 => return Err(MarketError::RateLimited),
        _ => {}
    }

    match serde_json::from_str::<Envelope<T>>(text) {
        Ok(Envelope {
            error: Some(error), ..
        }) => Err(if error.is_unauthorized() {
            MarketError::Unauthorized
        } else {
            MarketError::Api(error)
        }),
        Ok(Envelope {
            data: Some(data), ..
        }) if status.is_success() => Ok(data),
        Ok(_) if status.is_success() => Err(MarketError::Parse(
            "the response contains no data".to_string(),
        )),
        Ok(_) => Err(http_error(status, text)),
        Err(err) if status.is_success() => Err(MarketError::Parse(err.to_string())),
        Err(_) => Err(http_error(status, text)),
    }
}

fn http_error(status: StatusCode, text: &str) -> MarketError {
    let mut message: String = text.trim().chars().take(ERROR_BODY_LIMIT).collect();
    if message.is_empty() {
        message = status
            .canonical_reason()
            .unwrap_or("no response body")
            .to_string();
    }
    MarketError::Http {
        status: status.as_u16(),
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throttle_spaces_requests() {
        let mut throttle = Throttle::new(Duration::from_millis(350));
        let start = Instant::now();
        assert_eq!(throttle.delay_at(start), Duration::ZERO);

        throttle.last = Some(start);
        assert_eq!(
            throttle.delay_at(start + Duration::from_millis(100)),
            Duration::from_millis(250)
        );
        assert_eq!(
            throttle.delay_at(start + Duration::from_millis(400)),
            Duration::ZERO
        );
    }

    #[test]
    fn throttle_pauses_after_rate_limit() {
        let mut throttle = Throttle::new(Duration::from_millis(350));
        let start = Instant::now();
        throttle.last = Some(start);
        throttle.back_off(start, Duration::from_secs(10));

        // The pause outlasts the normal spacing.
        assert_eq!(throttle.delay_at(start), Duration::from_secs(10));
        assert_eq!(
            throttle.delay_at(start + Duration::from_secs(4)),
            Duration::from_secs(6)
        );
        assert_eq!(
            throttle.delay_at(start + Duration::from_secs(10)),
            Duration::ZERO
        );
    }

    #[test]
    fn platform_headers_follow_the_settings() {
        let headers = platform_headers(MarketPlatform::Pc, false);
        assert_eq!(headers.get("Platform").unwrap(), "pc");
        assert!(headers.get("Crossplay").is_none());

        let headers = platform_headers(MarketPlatform::Switch, true);
        assert_eq!(headers.get("Platform").unwrap(), "switch");
        assert_eq!(headers.get("Crossplay").unwrap(), "true");
    }

    #[test]
    fn user_agent_names_the_app_and_its_repository() {
        assert!(USER_AGENT.starts_with(concat!("wfinfo-rs/", env!("CARGO_PKG_VERSION"))));
        assert!(USER_AGENT.ends_with("(+https://gitlab.com/kriblin-tools/wfinfo-rs)"));
    }

    #[test]
    fn parse_response_maps_statuses_and_errors() {
        let ok = r#"{"apiVersion":"0.25.0","data":[1,2],"error":null}"#;
        let data: Vec<u32> = parse_response(StatusCode::OK, ok).unwrap();
        assert_eq!(data, vec![1, 2]);

        assert!(matches!(
            parse_response::<Value>(StatusCode::UNAUTHORIZED, ""),
            Err(MarketError::Unauthorized)
        ));
        assert!(matches!(
            parse_response::<Value>(StatusCode::TOO_MANY_REQUESTS, ""),
            Err(MarketError::RateLimited)
        ));

        let invalid = r#"{"apiVersion":"0.25.0","data":null,
            "error":{"request":[],"inputs":{"platinum":"app.field.tooSmall"}}}"#;
        match parse_response::<Value>(StatusCode::BAD_REQUEST, invalid) {
            Err(MarketError::Api(error)) => assert_eq!(error.to_string(), "platinum: tooSmall"),
            other => panic!("unexpected result: {other:?}"),
        }

        match parse_response::<Value>(StatusCode::BAD_GATEWAY, "<html>bad gateway</html>") {
            Err(MarketError::Http { status, .. }) => assert_eq!(status, 502),
            other => panic!("unexpected result: {other:?}"),
        }
    }
}
