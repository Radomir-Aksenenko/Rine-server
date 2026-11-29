//! Vanilla Source RCON TCP server (`net.minecraft.server.rcon.thread.RconThread`
//! & `RconClient`).
//!
//! Runs completely asynchronously off the game loop and submits authenticated
//! commands through a bounded channel, waking the game loop immediately.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use subtle::ConstantTimeEq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

const TYPE_RESPONSE: i32 = 0;
const TYPE_EXEC_COMMAND: i32 = 2;
const TYPE_AUTH_RESPONSE: i32 = 2;
const TYPE_AUTH: i32 = 3;
const MAX_PACKET_LEN: usize = 4096;
const MAX_RESPONSE_CHUNK: usize = 4096;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(300);

/// An authenticated RCON command forwarded to the game thread.
pub struct RconCommand {
    pub command: String,
    pub addr: SocketAddr,
    pub reply: oneshot::Sender<String>,
}

/// Spawns the RCON TCP listener on `bind` (`<ip>:<rcon_port>`).
pub async fn listen(
    bind: String,
    password: String,
    cmd_tx: crossbeam_channel::Sender<RconCommand>,
    wake: crossbeam_channel::Sender<()>,
) -> anyhow::Result<()> {
    if password.is_empty() {
        tracing::warn!("RCON enabled without password — refusing to start RCON listener");
        return Ok(());
    }
    let listener = TcpListener::bind(&bind).await?;
    tracing::info!("RCON listening on {bind}");
    let password = Arc::new(password);
    loop {
        let (sock, addr) = listener.accept().await?;
        let _ = sock.set_nodelay(true);
        let pass = password.clone();
        let tx = cmd_tx.clone();
        let wake = wake.clone();
        tokio::spawn(async move {
            let _ = handle_client(sock, addr, &pass, tx, wake).await;
        });
    }
}

async fn handle_client(
    mut sock: TcpStream,
    addr: SocketAddr,
    password: &str,
    cmd_tx: crossbeam_channel::Sender<RconCommand>,
    wake: crossbeam_channel::Sender<()>,
) -> anyhow::Result<()> {
    let mut authed = false;
    let mut len_buf = [0u8; 4];
    let mut body = Vec::with_capacity(1460);

    loop {
        match tokio::time::timeout(CLIENT_TIMEOUT, sock.read_exact(&mut len_buf)).await {
            Ok(Ok(_)) => {}
            _ => return Ok(()),
        }
        let pkt_len = i32::from_le_bytes(len_buf);
        if !(10..=MAX_PACKET_LEN as i32).contains(&pkt_len) {
            return Ok(());
        }
        let pkt_len = pkt_len as usize;
        body.resize(pkt_len, 0);
        if tokio::time::timeout(CLIENT_TIMEOUT, sock.read_exact(&mut body)).await.is_err() {
            return Ok(());
        }
        let req_id = i32::from_le_bytes([body[0], body[1], body[2], body[3]]);
        let kind = i32::from_le_bytes([body[4], body[5], body[6], body[7]]);
        let payload = read_cstr(&body[8..]);

        match kind {
            TYPE_AUTH => {
                let ok = !payload.is_empty()
                    && payload.len() == password.len()
                    && bool::from(payload.as_bytes().ct_eq(password.as_bytes()));
                if ok {
                    authed = true;
                    write_packet(&mut sock, req_id, TYPE_AUTH_RESPONSE, "").await?;
                } else {
                    authed = false;
                    write_packet(&mut sock, -1, TYPE_AUTH_RESPONSE, "").await?;
                }
            }
            TYPE_EXEC_COMMAND => {
                if !authed {
                    write_packet(&mut sock, -1, TYPE_AUTH_RESPONSE, "").await?;
                    continue;
                }
                let (reply_tx, reply_rx) = oneshot::channel();
                if cmd_tx
                    .send(RconCommand { command: payload.to_string(), addr, reply: reply_tx })
                    .is_err()
                {
                    return Ok(());
                }
                let _ = wake.try_send(());
                let response = match tokio::time::timeout(Duration::from_secs(10), reply_rx).await {
                    Ok(Ok(s)) => s,
                    _ => String::new(),
                };
                send_chunked(&mut sock, req_id, &response).await?;
            }
            other => {
                let msg = format!("Unknown request {:x}", other);
                send_chunked(&mut sock, req_id, &msg).await?;
            }
        }
    }
}

fn read_cstr(bytes: &[u8]) -> &str {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    std::str::from_utf8(&bytes[..end]).unwrap_or("")
}

async fn write_packet(sock: &mut TcpStream, req_id: i32, kind: i32, payload: &str) -> anyhow::Result<()> {
    let bytes = payload.as_bytes();
    let pkt_len = (bytes.len() + 10) as i32;
    let mut out = Vec::with_capacity(bytes.len() + 14);
    out.extend_from_slice(&pkt_len.to_le_bytes());
    out.extend_from_slice(&req_id.to_le_bytes());
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(bytes);
    out.extend_from_slice(&[0, 0]);
    sock.write_all(&out).await?;
    Ok(())
}

async fn send_chunked(sock: &mut TcpStream, req_id: i32, mut text: &str) -> anyhow::Result<()> {
    loop {
        if text.len() <= MAX_RESPONSE_CHUNK {
            write_packet(sock, req_id, TYPE_RESPONSE, text).await?;
            return Ok(());
        }
        let mut split = MAX_RESPONSE_CHUNK;
        while split > 0 && !text.is_char_boundary(split) {
            split -= 1;
        }
        let (head, tail) = text.split_at(split);
        write_packet(sock, req_id, TYPE_RESPONSE, head).await?;
        text = tail;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn read_rcon_packet(sock: &mut TcpStream) -> (i32, i32, String) {
        let mut len_buf = [0u8; 4];
        sock.read_exact(&mut len_buf).await.unwrap();
        let len = i32::from_le_bytes(len_buf) as usize;
        let mut buf = vec![0u8; len];
        sock.read_exact(&mut buf).await.unwrap();
        let id = i32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
        let kind = i32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
        let text = read_cstr(&buf[8..]).to_string();
        (id, kind, text)
    }

    #[tokio::test]
    async fn rcon_auth_and_command_roundtrip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (cmd_tx, cmd_rx) = crossbeam_channel::unbounded::<RconCommand>();
        let (wake_tx, _wake_rx) = crossbeam_channel::bounded::<()>(1);

        tokio::spawn(async move {
            let (sock, peer) = listener.accept().await.unwrap();
            let _ = handle_client(sock, peer, "secret123", cmd_tx, wake_tx).await;
        });

        // Fake game loop answering one command.
        std::thread::spawn(move || {
            if let Ok(req) = cmd_rx.recv() {
                let _ = req.reply.send(format!("ran: {}", req.command));
            }
        });

        let mut client = TcpStream::connect(addr).await.unwrap();
        // Wrong password
        write_packet(&mut client, 1, TYPE_AUTH, "wrong").await.unwrap();
        let (id, kind, _) = read_rcon_packet(&mut client).await;
        assert_eq!(id, -1);
        assert_eq!(kind, TYPE_AUTH_RESPONSE);

        // Right password
        write_packet(&mut client, 2, TYPE_AUTH, "secret123").await.unwrap();
        let (id, kind, _) = read_rcon_packet(&mut client).await;
        assert_eq!(id, 2);
        assert_eq!(kind, TYPE_AUTH_RESPONSE);

        // Execute command
        write_packet(&mut client, 3, TYPE_EXEC_COMMAND, "list").await.unwrap();
        let (id, kind, body) = read_rcon_packet(&mut client).await;
        assert_eq!(id, 3);
        assert_eq!(kind, TYPE_RESPONSE);
        assert_eq!(body, "ran: list");
    }
}
