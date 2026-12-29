use anyhow::{Context, Result, ensure};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async, tungstenite::client::IntoClientRequest,
};

pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub struct Api {
    base: Url,
    client: Client,
    token: String,
}

impl Api {
    pub fn origin(base: &str) -> Result<Url> {
        let base = Url::parse(base)?;
        ensure!(
            base.origin().ascii_serialization() == base.as_str().trim_end_matches('/'),
            "expected an origin such as https://dandelions.fun"
        );
        ensure!(
            base.scheme() == "https"
                || (base.scheme() == "http"
                    && matches!(base.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))),
            "plain HTTP only allowed on loopback"
        );
        Ok(base)
    }

    pub fn new(base: &str) -> Result<Self> {
        let base = Self::origin(base)?;
        let mut builder = Client::builder();
        if base.scheme() == "http" {
            // Only loopback can use HTTP. Do not forward lab credentials to a proxy.
            builder = builder.no_proxy();
        }
        let client = builder
            .timeout(Duration::from_secs(12))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            base,
            client,
            token: String::new(),
        })
    }

    pub(crate) async fn request(&self, path: &str, body: Option<Value>) -> Result<Value> {
        let url = self.base.join(&format!("/api/{path}"))?;
        let mut req = if let Some(body) = body {
            self.client.post(url).json(&body)
        } else {
            self.client.get(url)
        };
        if !self.token.is_empty() {
            req = req.bearer_auth(&self.token);
        }
        let res = req.send().await?;
        res.error_for_status_ref()?;
        ensure!(res.status().is_success(), "{path}: HTTP {}", res.status());
        Ok(res.json().await?)
    }

    pub async fn login(&mut self, username: &str, password: &str) -> Result<()> {
        self.authenticate(username, password, false, false)
            .await
            .map(|_| ())
    }

    pub async fn authenticate(
        &mut self,
        username: &str,
        password: &str,
        register: bool,
        remember: bool,
    ) -> Result<Option<String>> {
        let data = self
            .request(
                if register { "register" } else { "login" },
                Some(json!({"username":username.trim(),"password":password,"remember":remember})),
            )
            .await?;
        self.token = text(&data, "token")?.into();
        Ok(data["refresh_token"]
            .as_str()
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_owned))
    }

    #[cfg(windows)]
    pub async fn refresh(&mut self, secret: &str) -> Result<()> {
        let data = self
            .request("refresh", Some(json!({"refresh_token":secret})))
            .await?;
        self.token = text(&data, "token")?.into();
        Ok(())
    }

    pub async fn join(&self, code: &str) -> Result<String> {
        let joined = self
            .request("rooms/join-by-code", Some(json!({"code":code})))
            .await?;
        let id = text(&joined["room"], "id")?;
        ensure!(
            id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "invalid room ID"
        );
        Ok(id.to_owned())
    }

    pub async fn connect(&self, id: &str) -> Result<(Socket, Socket)> {
        let info = self.request(&format!("rooms/{id}/token"), None).await?;
        let media = self
            .socket(&format!("mediasoup/{id}"), text(&info, "token")?)
            .await?;
        let room = self.socket(&format!("ws/room/{id}"), &self.token).await?;
        Ok((media, room))
    }

    async fn socket(&self, path: &str, token: &str) -> Result<Socket> {
        let mut url = self.base.join(&format!("/api/{path}"))?;
        url.set_scheme(if self.base.scheme() == "https" {
            "wss"
        } else {
            "ws"
        })
        .map_err(|_| anyhow::anyhow!("WS url"))?;
        url.query_pairs_mut().append_pair("token", token);
        let mut req = url.as_str().into_client_request()?;
        req.headers_mut()
            .insert("Origin", self.base.origin().ascii_serialization().parse()?);
        let result = tokio::time::timeout(Duration::from_secs(12), connect_async(req)).await?;
        Ok(result.with_context(|| format!("{path} handshake"))?.0)
    }

    pub async fn logout(&self) -> Result<()> {
        self.request("logout", Some(json!({}))).await?;
        Ok(())
    }
}

pub fn permanent_error(error: &anyhow::Error) -> bool {
    use tokio_tungstenite::tungstenite::Error as WsError;
    let status = if let Some(e) = error.downcast_ref::<reqwest::Error>() {
        e.status().map(|s| s.as_u16())
    } else if let Some(WsError::Http(response)) = error.downcast_ref::<WsError>() {
        Some(response.status().as_u16())
    } else {
        None
    };
    matches!(status, Some(400..=499)) && !matches!(status, Some(408 | 429))
}

pub fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|v| !v.is_empty())
        .with_context(|| format!("missing {key}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_cleartext() {
        assert!(Api::origin("http://127.0.0.1:18080").is_ok());
        assert!(Api::origin("http://example.org").is_err());
        assert!(Api::origin("https://example.org/api").is_err());
    }
}
