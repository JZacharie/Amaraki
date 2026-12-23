//! Minimal zero-dependency async RESP2 client for Dragonfly / Redis short-term state
//! (Gatekeeper pending validations, repo locks, ephemeral session cache with TTL).

use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tracing::warn;

const IO_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DragonflyEndpoint {
    pub addr: String,
    pub password: Option<String>,
}

/// Parses `redis://[:password@]host[:port][/db]` or `host:port`.
pub fn parse_dragonfly_url(raw: &str) -> Option<DragonflyEndpoint> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let without_scheme = trimmed
        .strip_prefix("redis://")
        .or_else(|| trimmed.strip_prefix("dragonfly://"))
        .unwrap_or(trimmed);

    // Strip optional /db suffix
    let authority = without_scheme.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return None;
    }

    let (password, host_port) = if let Some((auth, hp)) = authority.rsplit_once('@') {
        let pwd = auth
            .split_once(':')
            .map(|(_, p)| p)
            .unwrap_or(auth)
            .trim()
            .to_string();
        (if pwd.is_empty() { None } else { Some(pwd) }, hp)
    } else {
        (None, authority)
    };

    if host_port.is_empty() {
        return None;
    }

    let addr = if host_port.contains(':') {
        host_port.to_string()
    } else {
        format!("{}:6379", host_port)
    };

    Some(DragonflyEndpoint { addr, password })
}

/// Encodes a RESP2 array command (`*N\r\n$len\r\narg\r\n...`).
pub fn encode_resp_command(args: &[&str]) -> Vec<u8> {
    let mut buf = format!("*{}\r\n", args.len()).into_bytes();
    for arg in args {
        buf.extend_from_slice(format!("${}\r\n", arg.len()).as_bytes());
        buf.extend_from_slice(arg.as_bytes());
        buf.extend_from_slice(b"\r\n");
    }
    buf
}

#[derive(Debug, Clone)]
pub struct DragonflyClient {
    endpoint: DragonflyEndpoint,
}

impl DragonflyClient {
    /// Initializes from `DRAGONFLY_URL` or `REDIS_URL` if configured.
    pub fn from_env() -> Option<Self> {
        let raw = std::env::var("DRAGONFLY_URL")
            .or_else(|_| std::env::var("REDIS_URL"))
            .ok()?;
        let endpoint = parse_dragonfly_url(&raw)?;
        Some(Self { endpoint })
    }

    async fn send_command(&self, args: &[&str]) -> anyhow::Result<Option<String>> {
        let stream = tokio::time::timeout(IO_TIMEOUT, TcpStream::connect(&self.endpoint.addr))
            .await
            .map_err(|_| anyhow::anyhow!("Dragonfly connect timeout"))??;
        let (read_half, mut write_half) = stream.into_split();
        let mut reader = BufReader::new(read_half);

        if let Some(ref pwd) = self.endpoint.password {
            let auth_cmd = encode_resp_command(&["AUTH", pwd]);
            tokio::time::timeout(IO_TIMEOUT, write_half.write_all(&auth_cmd)).await??;
            let _ = read_resp_value(&mut reader).await?;
        }

        let cmd = encode_resp_command(args);
        tokio::time::timeout(IO_TIMEOUT, write_half.write_all(&cmd)).await??;
        read_resp_value(&mut reader).await
    }

    pub async fn get(&self, key: &str) -> Option<String> {
        match self.send_command(&["GET", key]).await {
            Ok(val) => val,
            Err(e) => {
                warn!(
                    "Dragonfly GET '{}' failed (falling back to local memory): {}",
                    key, e
                );
                None
            }
        }
    }

    pub async fn set_ex(&self, key: &str, value: &str, ttl_secs: u64) {
        let ttl = ttl_secs.max(1).to_string();
        if let Err(e) = self.send_command(&["SETEX", key, &ttl, value]).await {
            warn!(
                "Dragonfly SETEX '{}' failed (local memory still updated): {}",
                key, e
            );
        }
    }

    pub async fn del(&self, key: &str) {
        if let Err(e) = self.send_command(&["DEL", key]).await {
            warn!("Dragonfly DEL '{}' failed: {}", key, e);
        }
    }
}

async fn read_resp_value<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
) -> anyhow::Result<Option<String>> {
    let mut line = String::new();
    let n = tokio::time::timeout(IO_TIMEOUT, reader.read_line(&mut line)).await??;
    if n == 0 {
        anyhow::bail!("Unexpected EOF from Dragonfly");
    }
    let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
    if let Some(rest) = trimmed.strip_prefix('+') {
        return Ok(Some(rest.to_string()));
    }
    if let Some(rest) = trimmed.strip_prefix(':') {
        return Ok(Some(rest.to_string()));
    }
    if let Some(err_msg) = trimmed.strip_prefix('-') {
        anyhow::bail!("Dragonfly error: {}", err_msg);
    }
    if let Some(len_str) = trimmed.strip_prefix('$') {
        let len: isize = len_str.parse()?;
        if len < 0 {
            return Ok(None);
        }
        let mut buf = vec![0u8; len as usize];
        tokio::time::timeout(IO_TIMEOUT, reader.read_exact(&mut buf)).await??;
        let mut crlf = [0u8; 2];
        tokio::time::timeout(IO_TIMEOUT, reader.read_exact(&mut crlf)).await??;
        return Ok(Some(String::from_utf8_lossy(&buf).to_string()));
    }
    anyhow::bail!("Unsupported RESP response: {}", trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_dragonfly_url() {
        let ep = parse_dragonfly_url("redis://dragonfly-s.dragonfly-s.svc.cluster.local:6379/0")
            .expect("valid url");
        assert_eq!(ep.addr, "dragonfly-s.dragonfly-s.svc.cluster.local:6379");
        assert_eq!(ep.password, None);

        let ep_auth =
            parse_dragonfly_url("redis://:s3cr3t@127.0.0.1:6379").expect("valid auth url");
        assert_eq!(ep_auth.addr, "127.0.0.1:6379");
        assert_eq!(ep_auth.password.as_deref(), Some("s3cr3t"));

        assert!(parse_dragonfly_url("   ").is_none());
    }

    #[test]
    fn test_encode_resp_command() {
        let encoded = encode_resp_command(&["SETEX", "k1", "60", "val"]);
        assert_eq!(
            String::from_utf8(encoded).unwrap(),
            "*4\r\n$5\r\nSETEX\r\n$2\r\nk1\r\n$2\r\n60\r\n$3\r\nval\r\n"
        );
    }
}
