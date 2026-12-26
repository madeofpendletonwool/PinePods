//! An HTTP client with reqwest's request methods that knows the way to the server.

use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{
    AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, HeaderName, HeaderValue, LOCATION,
};
use reqwest::{IntoUrl, Method, Request, Response, StatusCode, Url};
use serde::Serialize;

use super::connection::Connection;

const MAX_REDIRECTS: usize = 10;

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("{0}")]
    Http(#[source] reqwest::Error),
    #[error("your server can't be reached at either of its addresses")]
    NoAddress,
    #[error("too many redirects")]
    Redirects,
}

impl NetError {
    /// Media URLs carry the API key, so errors are shown without them.
    pub fn without_url(self) -> Self {
        match self {
            Self::Http(e) => Self::Http(e.without_url()),
            other => other,
        }
    }

    fn never_connected(&self) -> bool {
        matches!(self, Self::Http(e) if e.is_connect())
    }

    fn timed_out(&self) -> bool {
        matches!(self, Self::Http(e) if e.is_timeout())
    }
}

impl From<reqwest::Error> for NetError {
    fn from(e: reqwest::Error) -> Self {
        Self::Http(e)
    }
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    connection: Arc<Connection>,
}

impl Client {
    /// `builder` should carry timeouts and the user agent; redirects are followed here.
    pub fn build(
        builder: reqwest::ClientBuilder,
        connection: Arc<Connection>,
    ) -> reqwest::Result<Self> {
        Ok(Self {
            http: builder
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            connection,
        })
    }

    pub fn get(&self, url: impl IntoUrl) -> RequestBuilder {
        self.request(Method::GET, url)
    }

    pub fn post(&self, url: impl IntoUrl) -> RequestBuilder {
        self.request(Method::POST, url)
    }

    pub fn put(&self, url: impl IntoUrl) -> RequestBuilder {
        self.request(Method::PUT, url)
    }

    pub fn delete(&self, url: impl IntoUrl) -> RequestBuilder {
        self.request(Method::DELETE, url)
    }

    pub fn request(&self, method: Method, url: impl IntoUrl) -> RequestBuilder {
        RequestBuilder {
            inner: self.http.request(method, url),
            client: self.clone(),
        }
    }

    pub async fn execute(&self, request: Request) -> Result<Response, NetError> {
        let ours = self.connection.is_ours(request.url());
        let result = self.reach(request).await;
        let lost = match &result {
            Ok(response) => super::presence::is_gateway(response.status().as_u16()),
            Err(e) => !matches!(e, NetError::Redirects),
        };
        if ours && lost {
            self.connection.doubt();
        }
        result
    }

    async fn reach(&self, request: Request) -> Result<Response, NetError> {
        let original = request.try_clone();
        let route = self.connection.route(request.url()).await?;
        let address = route.as_ref().map(|r| r.address.clone());
        match self.send(request, route).await {
            Err(e) if e.never_connected() || e.timed_out() => {
                let (Some(address), Some(request)) = (address, original) else {
                    return Err(e);
                };
                // Work out whether the other address does better, and use it if so.
                self.connection.report_failure(&address).await;
                let again = e.never_connected() || request.method() == Method::GET;
                match self.connection.route(request.url()).await {
                    Ok(Some(route)) if again && route.address != address => {
                        self.send(request, Some(route)).await
                    }
                    _ => Err(e),
                }
            }
            other => other,
        }
    }

    async fn send(
        &self,
        mut request: Request,
        route: Option<super::connection::Route>,
    ) -> Result<Response, NetError> {
        if let Some(route) = &route {
            *request.url_mut() = route.url.clone();
            for (name, value) in &route.headers {
                request.headers_mut().insert(name.clone(), value.clone());
            }
        }
        for _ in 0..=MAX_REDIRECTS {
            let next = request.try_clone();
            let from = request.url().clone();
            let response = self.http.execute(request).await?;
            let (Some(target), Some(next)) = (redirect_target(&response, &from), next) else {
                return Ok(response);
            };
            request = redirected(next, response.status(), &from, target, route.as_ref());
        }
        Err(NetError::Redirects)
    }
}

fn redirect_target(response: &Response, from: &Url) -> Option<Url> {
    if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = response.headers().get(LOCATION)?.to_str().ok()?;
    from.join(location)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}

/// The next request of a redirect. Sign-in details stay behind when it leads anywhere
/// but the same host (or that host over https), custom headers when it leaves the
/// server's own address at all.
fn redirected(
    mut request: Request,
    status: StatusCode,
    from: &Url,
    to: Url,
    route: Option<&super::connection::Route>,
) -> Request {
    let to_get = status == StatusCode::SEE_OTHER
        || (matches!(status.as_u16(), 301 | 302) && request.method() == Method::POST);
    if to_get && request.method() != Method::HEAD {
        *request.method_mut() = Method::GET;
        *request.body_mut() = None;
        request.headers_mut().remove(CONTENT_TYPE);
        request.headers_mut().remove(CONTENT_LENGTH);
    }
    let upgraded =
        from.scheme() == "http" && to.scheme() == "https" && from.host_str() == to.host_str();
    if !same_origin(from, &to) && !upgraded {
        for name in [AUTHORIZATION, COOKIE, HeaderName::from_static("api-key")] {
            request.headers_mut().remove(name);
        }
    }
    if let Some(route) = route
        && !same_origin(from, &to)
    {
        for name in route.headers.keys() {
            request.headers_mut().remove(name);
        }
    }
    *request.url_mut() = to;
    request
}

/// Mirrors the parts of reqwest's builder the app uses.
pub struct RequestBuilder {
    inner: reqwest::RequestBuilder,
    client: Client,
}

impl RequestBuilder {
    fn map(self, f: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder) -> Self {
        Self {
            inner: f(self.inner),
            client: self.client,
        }
    }

    pub fn header<K, V>(self, name: K, value: V) -> Self
    where
        HeaderName: TryFrom<K>,
        <HeaderName as TryFrom<K>>::Error: Into<http::Error>,
        HeaderValue: TryFrom<V>,
        <HeaderValue as TryFrom<V>>::Error: Into<http::Error>,
    {
        self.map(|r| r.header(name, value))
    }

    pub fn json<T: Serialize + ?Sized>(self, body: &T) -> Self {
        self.map(|r| r.json(body))
    }

    pub fn query<T: Serialize + ?Sized>(self, query: &T) -> Self {
        self.map(|r| r.query(query))
    }

    pub fn multipart(self, form: reqwest::multipart::Form) -> Self {
        self.map(|r| r.multipart(form))
    }

    pub fn timeout(self, timeout: Duration) -> Self {
        self.map(|r| r.timeout(timeout))
    }

    pub async fn send(self) -> Result<Response, NetError> {
        let request = self.inner.build()?;
        self.client.execute(request).await
    }
}
