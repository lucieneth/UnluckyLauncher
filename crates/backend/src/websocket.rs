//! The client side of a WebSocket (RFC 6455), just enough for the live connection to Unlucky Hosting.
//! It runs over a connection that `reqwest` opened, so there is still only one HTTP client.

use std::io;

use base64::Engine;
use rand::RngCore;
use sha1::{Digest, Sha1};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MAX_MESSAGE: usize = 64 * 1024 * 1024;

const CONTINUATION: u8 = 0x0;
const TEXT: u8 = 0x1;
const BINARY: u8 = 0x2;
const CLOSE: u8 = 0x8;
const PING: u8 = 0x9;
const PONG: u8 = 0xA;

#[derive(Debug, PartialEq, Eq)]
pub enum Incoming {
    Message(Vec<u8>),
    Ping(Vec<u8>),
    Pong,
    /// The code tells why the other side ended it
    Close(Option<u16>),
}

pub fn new_key() -> String {
    let mut key = [0_u8; 16];
    rand::thread_rng().fill_bytes(&mut key);
    base64::engine::general_purpose::STANDARD.encode(key)
}

/// What the server has to answer to `key`, so that a plain web server isn't taken for a WebSocket
pub fn accept_for(key: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(key.as_bytes());
    hasher.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    base64::engine::general_purpose::STANDARD.encode(hasher.finalize())
}

pub struct Reader<R> {
    stream: R,
    /// Beginning of a message that was split into more frames
    partial: Option<Vec<u8>>,
}

impl<R: AsyncRead + Unpin> Reader<R> {
    pub fn new(stream: R) -> Self {
        Self { stream, partial: None }
    }

    /// Not cancel safe: a dropped call may lose the beginning of a frame
    pub async fn next(&mut self) -> io::Result<Incoming> {
        loop {
            let mut head = [0_u8; 2];
            self.stream.read_exact(&mut head).await?;
            let last = head[0] & 0x80 != 0;
            let opcode = head[0] & 0x0F;
            if head[0] & 0x70 != 0 || head[1] & 0x80 != 0 {
                return Err(invalid("The server sent an invalid WebSocket frame"));
            }

            let length = match head[1] & 0x7F {
                126 => self.stream.read_u16().await? as u64,
                127 => self.stream.read_u64().await?,
                length => length as u64,
            };
            let so_far = self.partial.as_ref().map_or(0, Vec::len);
            if length > (MAX_MESSAGE - so_far.min(MAX_MESSAGE)) as u64 || (opcode >= CLOSE && (length > 125 || !last)) {
                return Err(invalid("The server sent a WebSocket message that is too large"));
            }
            let mut payload = vec![0_u8; length as usize];
            self.stream.read_exact(&mut payload).await?;

            match opcode {
                PING => return Ok(Incoming::Ping(payload)),
                PONG => return Ok(Incoming::Pong),
                CLOSE => return Ok(Incoming::Close(payload.get(..2).map(|code| u16::from_be_bytes([code[0], code[1]])))),
                TEXT | BINARY if self.partial.is_none() => {
                    if last {
                        return Ok(Incoming::Message(payload));
                    }
                    self.partial = Some(payload);
                },
                CONTINUATION if self.partial.is_some() => {
                    let mut message = self.partial.take().unwrap_or_default();
                    message.extend_from_slice(&payload);
                    if last {
                        return Ok(Incoming::Message(message));
                    }
                    self.partial = Some(message);
                },
                _ => return Err(invalid("The server sent an unexpected WebSocket frame")),
            }
        }
    }
}

pub struct Writer<W> {
    stream: W,
}

impl<W: AsyncWrite + Unpin> Writer<W> {
    pub fn new(stream: W) -> Self {
        Self { stream }
    }

    pub async fn text(&mut self, text: &str) -> io::Result<()> {
        self.frame(TEXT, text.as_bytes()).await
    }

    pub async fn pong(&mut self, payload: &[u8]) -> io::Result<()> {
        self.frame(PONG, payload).await
    }

    async fn frame(&mut self, opcode: u8, payload: &[u8]) -> io::Result<()> {
        let mut mask = [0_u8; 4];
        rand::thread_rng().fill_bytes(&mut mask);

        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | opcode);
        match payload.len() {
            length @ 0..=125 => frame.push(0x80 | length as u8),
            length @ 126..=0xFFFF => {
                frame.push(0x80 | 126);
                frame.extend_from_slice(&(length as u16).to_be_bytes());
            },
            length => {
                frame.push(0x80 | 127);
                frame.extend_from_slice(&(length as u64).to_be_bytes());
            },
        }
        frame.extend_from_slice(&mask);
        frame.extend(payload.iter().enumerate().map(|(index, byte)| byte ^ mask[index % 4]));

        self.stream.write_all(&frame).await?;
        self.stream.flush().await
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_the_key_from_the_standard() {
        assert_eq!(accept_for("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[tokio::test]
    async fn joins_split_messages_around_a_ping() {
        let bytes: &[u8] = &[0x01, 2, b'a', b'b', 0x89, 1, b'!', 0x80, 1, b'c', 0x88, 2, 0x11, 0x31];
        let mut reader = Reader::new(bytes);
        assert_eq!(reader.next().await.unwrap(), Incoming::Ping(b"!".to_vec()));
        assert_eq!(reader.next().await.unwrap(), Incoming::Message(b"abc".to_vec()));
        assert_eq!(reader.next().await.unwrap(), Incoming::Close(Some(4401)));
        assert!(reader.next().await.is_err());
    }

    #[tokio::test]
    async fn masks_what_it_sends() {
        let mut written = Vec::new();
        Writer::new(&mut written).text(&"x".repeat(300)).await.unwrap();
        assert_eq!(&written[..4], &[0x81, 0x80 | 126, 1, 44]);
        let mask = &written[4..8];
        assert!(written[8..].iter().enumerate().all(|(index, byte)| byte ^ mask[index % 4] == b'x'));
        assert_eq!(written.len(), 308);
    }
}
