use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD},
};
use pi_remote_protocol::{Channel, ClientHandshake, HostIdentity};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs},
    time::Duration,
};
use tungstenite::{Message, WebSocket, protocol::WebSocketConfig};
use x25519_dalek::StaticSecret;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairOffer {
    v: u32,
    #[serde(flatten)]
    pub host: SavedHost,
    pair_token: String,
    pub exp: i64,
}

/// Only public pairing data survives a cold start. A one-time token is never serialized.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedHost {
    pub host_id: String,
    pub host_name: String,
    host_pub: String,
    endpoints: Vec<String>,
}

fn private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            a.is_loopback()
                || a.is_private()
                || a.is_link_local()
                || (a.octets()[0] == 100 && (64..128).contains(&a.octets()[1]))
        }
        IpAddr::V6(a) => a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local(),
    }
}

fn endpoint(address: &str) -> Option<(&str, u16)> {
    let rest = address.strip_prefix("ws://")?;
    let (host, port) = rest.strip_suffix('/').unwrap_or(rest).rsplit_once(':')?;
    if port.is_empty() || port.len() > 5 || !port.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let port = port.parse::<u16>().ok().filter(|p| *p != 0)?;
    let bare = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if let Ok(ip) = bare.parse::<IpAddr>() {
        return (private(ip) && (ip.is_ipv4() && host == bare || ip.is_ipv6() && host != bare))
            .then_some((bare, port));
    }
    let lower = bare.trim_end_matches('.').to_ascii_lowercase();
    let prefix = lower.strip_suffix(".ts.net")?;
    prefix
        .split('.')
        .all(|s| {
            !s.is_empty()
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
        .then_some((bare, port))
}

impl PairOffer {
    pub fn decode(link: &str) -> Result<Self> {
        let encoded = link
            .trim()
            .strip_prefix("pidesk://pair#")
            .context("Paste a Pi Desktop pairing link")?
            .trim_end_matches('=');
        let data = URL_SAFE_NO_PAD
            .decode(encoded)
            .or_else(|_| STANDARD_NO_PAD.decode(encoded))
            .context("Invalid pairing link encoding")?;
        let mut offer: Self = serde_json::from_slice(&data).context("Invalid pairing offer")?;
        ensure!(
            offer.v == 1 && offer.pair_token.len() >= 16,
            "Unsupported or incomplete pairing offer"
        );
        pi_remote_protocol::key_bytes(&offer.host.host_pub)?;
        offer.host.endpoints.retain(|s| endpoint(s).is_some());
        ensure!(
            !offer.host.endpoints.is_empty(),
            "The offer has no private-network endpoint"
        );
        Ok(offer)
    }

    /// Only try another endpoint before authentication has consumed a one-time offer.
    pub fn connect(&self, device: &StaticSecret, name: &str) -> Result<Connection> {
        self.host.dial(device, name, Some(self.pair_token.as_str()))
    }
}

impl SavedHost {
    pub fn reconnect(&self, device: &StaticSecret, name: &str) -> Result<Connection> {
        self.dial(device, name, None)
    }

    fn dial(
        &self,
        device: &StaticSecret,
        name: &str,
        pair_token: Option<&str>,
    ) -> Result<Connection> {
        let host_key = pi_remote_protocol::key_bytes(&self.host_pub)?;
        let mut last = anyhow!("Desktop is unreachable");
        for address in &self.endpoints {
            let Some((host, port)) = endpoint(address) else {
                continue;
            };
            let endpoints = match (host, port).to_socket_addrs() {
                Ok(e) => e,
                Err(e) => {
                    last = e.into();
                    continue;
                }
            };
            for target in endpoints.filter(|a| private(a.ip())) {
                let mut ws = match connect_socket(address, target) {
                    Ok(ws) => ws,
                    Err(e) => {
                        last = e;
                        continue;
                    }
                };
                let (hello, pending) =
                    ClientHandshake::start(device, host_key, name, "android", pair_token)?;
                ws.send(Message::Text(hello.to_string().into()))?;
                let reply = ws.read()?;
                let text = match reply {
                    Message::Text(s) => s,
                    Message::Close(_) => bail!("Desktop refused pairing"),
                    _ => bail!("Expected desktop handshake"),
                };
                let (peer, channel) = pending.finish(&text)?;
                ensure!(
                    peer.host_id == self.host_id,
                    "The paired desktop identity changed"
                );
                let mut link = Connection {
                    ws,
                    channel,
                    peer,
                    session_create: false,
                    next_id: 0,
                    host: self.clone(),
                };
                let hello = link.call("host.hello", hello_params(), |_, _| {})?;
                ensure!(
                    hello["hostId"] == link.peer.host_id
                        && hello["deviceId"] == link.peer.device_id,
                    "Desktop hello identity changed"
                );
                if let Some(role) = hello["role"].as_str() {
                    link.peer.role = role.into();
                }
                link.session_create = supports_session_create(&hello);
                link.host.host_name = link.peer.host_name.clone();
                let mut endpoints = vec![address.clone()];
                for candidate in hello["endpoints"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .chain(self.endpoints.iter().map(String::as_str))
                {
                    if endpoints.len() >= 8 {
                        break;
                    }
                    if endpoint(candidate).is_some() && !endpoints.iter().any(|e| e == candidate) {
                        endpoints.push(candidate.to_owned());
                    }
                }
                link.host.endpoints = endpoints;
                return Ok(link);
            }
        }
        Err(last)
    }
}

fn connect_socket(endpoint: &str, address: SocketAddr) -> Result<WebSocket<TcpStream>> {
    let stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let cfg = WebSocketConfig::default()
        .read_buffer_size(4096)
        .write_buffer_size(0)
        .max_message_size(Some(16 * 1024 * 1024 + 17))
        .max_frame_size(Some(16 * 1024 * 1024 + 17));
    let (ws, _) = tungstenite::client::client_with_config(
        format!("{}/ws", endpoint.trim_end_matches('/')),
        stream,
        Some(cfg),
    )
    .map_err(|e| anyhow!("{e}"))?;
    Ok(ws)
}

pub(crate) fn supports_session_create(hello: &Value) -> bool {
    hello["features"]
        .as_array()
        .is_some_and(|features| features.iter().any(|f| f == "sessionCreate"))
}

pub(crate) fn hello_params() -> Value {
    json!({
        "app":{"name":"Pi Mobile","version":env!("CARGO_PKG_VERSION"),"platform":"android"},
        "caps":{"templates":["default","read","edit","write","bash","search"],"piUi":["stat-grid","chart","data-table","card-grid","diff","quiz","decision-tree","gantt"],"uiKinds":[]}
    })
}

pub struct Connection {
    pub peer: HostIdentity,
    pub session_create: bool,
    pub host: SavedHost,
    ws: WebSocket<TcpStream>,
    channel: Channel,
    next_id: u64,
}

impl Connection {
    pub(crate) fn socket(&self) -> &TcpStream {
        self.ws.get_ref()
    }

    pub(crate) fn pending_event(&mut self) -> Result<Option<Value>> {
        self.ws.get_ref().set_nonblocking(true)?;
        let message = self.ws.read();
        self.ws.get_ref().set_nonblocking(false)?;
        match message {
            Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {
                Ok(None)
            }
            Ok(Message::Binary(b)) => {
                let frame = self.channel.decrypt(b.to_vec())?;
                ensure!(frame["v"] == 1, "Unknown protocol version");
                match frame["k"].as_str() {
                    Some("evt") => Ok(Some(frame)),
                    Some("ping") => {
                        self.send(json!({"v":1,"k":"pong","id":frame["id"]}))?;
                        Ok(Some(Value::Null))
                    }
                    _ => bail!("Unexpected idle frame"),
                }
            }
            Ok(Message::Ping(_)) => {
                self.ws.flush()?;
                Ok(Some(Value::Null))
            }
            Ok(Message::Pong(_)) => Ok(Some(Value::Null)),
            Ok(_) => bail!("Desktop disconnected"),
            Err(e) => Err(e.into()),
        }
    }
    fn send(&mut self, frame: Value) -> Result<()> {
        let data = self
            .channel
            .encrypt(&frame)?
            .context("Remote request exceeds frame size")?;
        self.ws.send(Message::Binary(data.into()))?;
        Ok(())
    }
    /// All application events interleaved with a reply are delivered in transport order.
    pub fn call(
        &mut self,
        method: &str,
        params: Value,
        mut event: impl FnMut(&str, Value),
    ) -> Result<Value> {
        let id = self.id()?;
        self.send(json!({"v":1,"k":"req","id":id,"m":method,"p":params}))?;
        self.reply(&id, false, &mut event)
    }

    #[cfg(feature = "ui")]
    pub(crate) fn heartbeat(&mut self, mut event: impl FnMut(&str, Value)) -> Result<()> {
        let id = self.id()?;
        self.send(json!({"v":1,"k":"ping","id":id}))?;
        self.reply(&id, true, &mut event)?;
        Ok(())
    }

    fn id(&mut self) -> Result<String> {
        self.next_id = self
            .next_id
            .checked_add(1)
            .context("Request ID exhausted")?;
        Ok(self.next_id.to_string())
    }

    fn reply(
        &mut self,
        id: &str,
        ping: bool,
        event: &mut impl FnMut(&str, Value),
    ) -> Result<Value> {
        loop {
            let mut frame = match self.ws.read()? {
                Message::Binary(b) => self.channel.decrypt(b.to_vec())?,
                Message::Close(_) => bail!("Desktop disconnected"),
                Message::Ping(_) => {
                    self.ws.flush()?;
                    continue;
                }
                Message::Pong(_) => continue,
                _ => bail!("Expected an encrypted desktop frame"),
            };
            ensure!(frame["v"] == 1, "Unknown remote protocol version");
            match frame["k"].as_str() {
                Some("evt") => {
                    let payload = frame["p"].take();
                    event(frame["m"].as_str().context("Missing event name")?, payload);
                }
                Some("ping") => self.send(json!({"v":1,"k":"pong","id":frame["id"]}))?,
                Some("pong") if ping && frame["id"] == id => return Ok(Value::Null),
                Some("res") if !ping && frame["id"] == id && frame["ok"] == true => {
                    return Ok(frame
                        .as_object_mut()
                        .and_then(|o| o.remove("p"))
                        .unwrap_or(Value::Null));
                }
                Some("res") if frame["id"] == id => bail!(
                    "{}",
                    frame["err"]["message"]
                        .as_str()
                        .unwrap_or("Desktop request failed")
                ),
                _ => bail!("Unexpected desktop response"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_pair_link_endpoints_on_allowed_networks_are_dialled() {
        for a in [
            "ws://10.0.1.1:9342",
            "ws://[fd00::1]:1",
            "ws://one.test.ts.net:80/",
            "ws://100.64.0.1:42",
        ] {
            assert!(endpoint(a).is_some(), "{a}");
        }
        for a in [
            "ws://8.8.8.8:42",
            "ws://name.example:42",
            "ws://user@x.ts.net:80",
            "ws://[::1]/path:42",
            "ws://192.168.1.1:65536",
            "ws://10.1.1.1:0",
            "https://10.1.1.1:80",
        ] {
            assert!(endpoint(a).is_none(), "{a}");
        }
    }
}
