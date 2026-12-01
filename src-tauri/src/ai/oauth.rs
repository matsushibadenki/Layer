use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use openssl::{
    bn::BigNum, hash::MessageDigest, pkey::PKey, rand::rand_bytes, rsa::Rsa, sha::sha256,
    sign::Verifier,
};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use uuid::Uuid;

pub const RESOURCE: &str = "https://api.openai.com/v1";
const ISSUER: &str = "https://auth.openai.com";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const DYNAMIC: &str = "dynamic_agent_client";
const SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
type Result<T> = std::result::Result<T, &'static str>;

pub struct Session {
    pub client_id: String,
    pub access: String,
    refresh: String,
    expires: u64,
}

fn random() -> Result<String> {
    let mut bytes = [0; 32];
    rand_bytes(&mut bytes).map_err(|_| "aiAuth")?;
    Ok(B64.encode(bytes))
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn host_id(path: &Path) -> Result<String> {
    let read = || {
        let value = std::fs::read_to_string(path).map_err(|_| "aiAuth")?;
        Uuid::parse_str(value.trim()).map_err(|_| "aiAuth")
    };
    let id = if path.exists() {
        read()?
    } else {
        let id = Uuid::new_v4();
        let parent = path.parent().ok_or("aiAuth")?;
        std::fs::create_dir_all(parent).map_err(|_| "aiAuth")?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(path) {
            Ok(mut file) => {
                use std::io::Write;
                file.write_all(id.to_string().as_bytes())
                    .map_err(|_| "aiAuth")?;
                id
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => read()?,
            Err(_) => return Err("aiAuth"),
        }
    };
    Ok(format!("urn:uuid:{id}"))
}

#[derive(Deserialize, Serialize)]
struct Registration {
    client_id: String,
    account_hash: String,
}

pub async fn sign_in(client: &Client, path: &Path, new_account: bool) -> Result<(Session, bool)> {
    let host = host_id(path)?;
    let registration_path = path.with_file_name("chatgpt-registration.json");
    let returning: Option<Registration> = if new_account {
        None
    } else {
        match std::fs::read(&registration_path) {
            Ok(bytes) => Some(serde_json::from_slice(&bytes).map_err(|_| "aiAuth")?),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err("aiAuth"),
        }
    };
    let saved_id = returning.as_ref().map(|value| value.client_id.as_str());
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|_| "aiAuth")?;
    let port = listener.local_addr().map_err(|_| "aiAuth")?.port();
    let redirect = format!("http://127.0.0.1:{port}/auth/callback");
    let (state, nonce, verifier) = (random()?, random()?, random()?);
    let mut url =
        Url::parse("https://auth.openai.com/api/accounts/authorize").map_err(|_| "aiAuth")?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", saved_id.unwrap_or(DYNAMIC)),
        ("ext_agent_host_id", &host),
        ("response_type", "code"),
        ("redirect_uri", &redirect),
        ("scope", SCOPES),
        ("resource", RESOURCE),
        ("state", &state),
        ("nonce", &nonce),
        ("code_challenge_method", "S256"),
        ("code_challenge", &B64.encode(sha256(verifier.as_bytes()))),
    ]);
    if saved_id.is_none() {
        url.query_pairs_mut()
            .append_pair("agent_name_hint", "Layer");
    }
    open::that_detached(url.as_str()).map_err(|_| "aiAuth")?;
    let (code, issued) = tokio::time::timeout(
        Duration::from_secs(180),
        callback(listener, &redirect, &state, saved_id),
    )
    .await
    .map_err(|_| "aiTimeout")??;
    let tokens = exchange(
        client,
        &[
            ("grant_type", "authorization_code"),
            ("client_id", &issued),
            ("code", &code),
            ("code_verifier", &verifier),
            ("redirect_uri", &redirect),
            ("resource", RESOURCE),
        ],
    )
    .await?;
    let account_hash = verify_id(
        client,
        tokens["id_token"].as_str().ok_or("aiAuth")?,
        &issued,
        &nonce,
    )
    .await?;
    if returning
        .as_ref()
        .is_some_and(|account| account.account_hash != account_hash)
    {
        return Err("aiAuth");
    }
    let session = session(tokens, issued.clone(), None)?;
    if returning.is_none() {
        let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or("aiAuth")?)
            .map_err(|_| "aiAuth")?;
        serde_json::to_writer(
            &mut file,
            &Registration {
                client_id: issued,
                account_hash,
            },
        )
        .map_err(|_| "aiAuth")?;
        file.persist(registration_path).map_err(|_| "aiAuth")?;
    }
    Ok((session, returning.is_none()))
}

fn callback_params(
    redirect: &str,
    line: &str,
    state: &str,
    saved_id: Option<&str>,
) -> Option<Result<(String, String)>> {
    let mut parts = line.split_ascii_whitespace();
    if parts.next()? != "GET" {
        return None;
    }
    let query = parts.next()?.strip_prefix("/auth/callback?")?;
    let url = Url::parse(&format!("{redirect}?{query}")).ok()?;
    let mut params = std::collections::HashMap::new();
    for (key, value) in url.query_pairs() {
        if params
            .insert(key.into_owned(), value.into_owned())
            .is_some()
        {
            return None;
        }
    }
    if params.get("state")?.as_str() != state {
        return None;
    }
    if params.contains_key("error") {
        return Some(Err("aiDenied"));
    }
    let received = params.remove("client_id");
    if saved_id
        .zip(received.as_deref())
        .is_some_and(|(expected, actual)| expected != actual)
    {
        return Some(Err("aiAuth"));
    }
    let issued = received.or_else(|| saved_id.map(str::to_owned))?;
    let code = params.remove("code")?;
    if !issued.starts_with("oaiapp_") || issued.len() > 256 || code.is_empty() {
        return Some(Err("aiAuth"));
    }
    Some(Ok((code, issued)))
}

async fn callback(
    listener: TcpListener,
    redirect: &str,
    state: &str,
    saved_id: Option<&str>,
) -> Result<(String, String)> {
    loop {
        let (mut socket, _) = listener.accept().await.map_err(|_| "aiAuth")?;
        let mut buffer = Vec::new();
        let incoming = tokio::time::timeout(Duration::from_secs(2), async {
            let mut chunk = [0; 1024];
            while buffer.len() < 8192 {
                let received = socket.read(&mut chunk).await.ok()?;
                if received == 0 {
                    return None;
                }
                buffer.extend_from_slice(&chunk[..received]);
                if buffer.windows(2).any(|part| part == b"\r\n") {
                    return Some(());
                }
            }
            None
        })
        .await;
        let result = if matches!(incoming, Ok(Some(()))) {
            String::from_utf8_lossy(&buffer)
                .lines()
                .next()
                .and_then(|line| callback_params(redirect, line, state, saved_id))
        } else {
            None
        };
        let reply = if result.as_ref().is_some_and(|result| result.is_ok()) {
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nReturn to Layer to finish signing in. / Layer に戻ってください。 / 请返回 Layer。"
        } else {
            "HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nSign-in was not completed."
        };
        let _ =
            tokio::time::timeout(Duration::from_secs(2), socket.write_all(reply.as_bytes())).await;
        if let Some(result) = result {
            return result;
        }
    }
}

async fn exchange(client: &Client, fields: &[(&str, &str)]) -> Result<Value> {
    let response = client
        .post(TOKEN)
        .form(fields)
        .send()
        .await
        .map_err(|_| "aiNetwork")?;
    if response.status().is_client_error() {
        return Err("aiAuth");
    }
    response
        .error_for_status()
        .map_err(|_| "aiNetwork")?
        .json()
        .await
        .map_err(|_| "aiAuth")
}

fn session(tokens: Value, client_id: String, previous: Option<&Session>) -> Result<Session> {
    if !tokens["token_type"]
        .as_str()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("Bearer"))
    {
        return Err("aiAuth");
    }
    if let Some(scopes) = tokens["scope"].as_str() {
        if !["chatgpt.tokens.use.direct", "resource.invoke"]
            .iter()
            .all(|required| {
                scopes
                    .split_ascii_whitespace()
                    .any(|scope| scope == *required)
            })
        {
            return Err("aiDenied");
        }
    } else if previous.is_none() {
        return Err("aiDenied");
    }
    let access = tokens["access_token"]
        .as_str()
        .filter(|value| !value.is_empty())
        .ok_or("aiAuth")?
        .to_owned();
    let refresh = tokens["refresh_token"]
        .as_str()
        .filter(|value| !value.is_empty())
        .or_else(|| previous.map(|token| token.refresh.as_str()))
        .ok_or("aiAuth")?
        .to_owned();
    let expires = timestamp().saturating_add(
        tokens["expires_in"]
            .as_u64()
            .filter(|value| *value > 0)
            .ok_or("aiAuth")?,
    );
    Ok(Session {
        client_id,
        access,
        refresh,
        expires,
    })
}

impl Session {
    pub async fn access(&mut self, client: &Client) -> Result<&str> {
        if timestamp().saturating_add(45) >= self.expires {
            let tokens = exchange(
                client,
                &[
                    ("grant_type", "refresh_token"),
                    ("client_id", &self.client_id),
                    ("refresh_token", &self.refresh),
                    ("resource", RESOURCE),
                ],
            )
            .await?;
            *self = session(tokens, self.client_id.clone(), Some(self))?;
        }
        Ok(&self.access)
    }

    pub async fn revoke(self, client: &Client) -> Result<()> {
        let discovery: Value = client
            .get("https://auth.openai.com/.well-known/openid-configuration")
            .send()
            .await
            .map_err(|_| "aiRevoke")?
            .error_for_status()
            .map_err(|_| "aiRevoke")?
            .json()
            .await
            .map_err(|_| "aiRevoke")?;
        let endpoint = Url::parse(
            discovery["revocation_endpoint"]
                .as_str()
                .ok_or("aiRevoke")?,
        )
        .map_err(|_| "aiRevoke")?;
        if endpoint.origin().ascii_serialization() != ISSUER {
            return Err("aiRevoke");
        }
        client
            .post(endpoint)
            .form(&[
                ("token", self.refresh.as_str()),
                ("token_type_hint", "refresh_token"),
                ("client_id", self.client_id.as_str()),
            ])
            .send()
            .await
            .map_err(|_| "aiRevoke")?
            .error_for_status()
            .map_err(|_| "aiRevoke")?;
        Ok(())
    }
}

async fn verify_id(client: &Client, jwt: &str, issued: &str, nonce: &str) -> Result<String> {
    let [header, payload, signature]: [&str; 3] = jwt
        .split('.')
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| "aiAuth")?;
    let decode = |part: &str| B64.decode(part).map_err(|_| "aiAuth");
    let json = |part| serde_json::from_slice::<Value>(&decode(part)?).map_err(|_| "aiAuth");
    let header_json = json(header)?;
    if header_json["alg"] != "RS256" {
        return Err("aiAuth");
    }
    let kid = header_json["kid"].as_str().ok_or("aiAuth")?;
    let jwks: Value = client
        .get("https://auth.openai.com/.well-known/jwks.json")
        .send()
        .await
        .map_err(|_| "aiNetwork")?
        .error_for_status()
        .map_err(|_| "aiNetwork")?
        .json()
        .await
        .map_err(|_| "aiAuth")?;
    let key = jwks["keys"]
        .as_array()
        .and_then(|keys| {
            keys.iter()
                .find(|key| key["kid"] == kid && key["kty"] == "RSA")
        })
        .ok_or("aiAuth")?;
    let number = |name| {
        BigNum::from_slice(&decode(key[name].as_str().ok_or("aiAuth")?)?).map_err(|_| "aiAuth")
    };
    let rsa = Rsa::from_public_components(number("n")?, number("e")?).map_err(|_| "aiAuth")?;
    let key = PKey::from_rsa(rsa).map_err(|_| "aiAuth")?;
    let mut verifier = Verifier::new(MessageDigest::sha256(), &key).map_err(|_| "aiAuth")?;
    if !verifier
        .verify_oneshot(
            &decode(signature)?,
            format!("{header}.{payload}").as_bytes(),
        )
        .map_err(|_| "aiAuth")?
    {
        return Err("aiAuth");
    }
    let claims = json(payload)?;
    let audience = claims["aud"].as_str() == Some(issued)
        || claims["aud"].as_array().is_some_and(|items| {
            items.iter().any(|item| item == issued) && (items.len() == 1 || claims["azp"] == issued)
        });
    if claims["iss"] != ISSUER
        || !audience
        || claims["nonce"] != nonce
        || claims["sub"].as_str().is_none_or(str::is_empty)
        || claims["exp"]
            .as_u64()
            .is_none_or(|expires| expires <= timestamp())
    {
        return Err("aiAuth");
    }
    Ok(B64.encode(sha256(claims["sub"].as_str().ok_or("aiAuth")?.as_bytes())))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn callback_requires_path_and_matching_state() {
        let redirect = "http://127.0.0.1:9910/auth/callback";
        assert!(callback_params(
            redirect,
            "GET /auth/callback?state=wrong&code=abc&client_id=oaiapp_example HTTP/1.1",
            "right",
            None
        )
        .is_none());
        assert_eq!(
            callback_params(
                redirect,
                "GET /auth/callback?state=right&code=abc&client_id=oaiapp_example HTTP/1.1",
                "right",
                None
            ),
            Some(Ok(("abc".into(), "oaiapp_example".into())))
        );
        assert!(callback_params(
            redirect,
            "GET /other?state=right&code=abc&client_id=oaiapp_example HTTP/1.1",
            "right",
            None
        )
        .is_none());
        assert_eq!(
            callback_params(
                redirect,
                "GET /auth/callback?state=right&error=access_denied HTTP/1.1",
                "right",
                None
            ),
            Some(Err("aiDenied"))
        );
    }
}
