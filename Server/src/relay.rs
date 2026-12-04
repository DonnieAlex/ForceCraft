//! Shared transport helpers for the server, proxy, and broker.
//!
//! Both companion daemons speak the same p4 frame protocol as the server. This
//! module keeps endpoint parsing, plain/TLS connections, frame I/O, and process
//! daemonisation in one place.

use crate::protocol::{decode, encode, parse_body, Message, MAX_FRAME_SIZE};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::client::WebPkiServerVerifier;
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, SignatureScheme};

use crate::tls_revocation::{CrlServerVerifier, CrlStore};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Once};
use std::time::Duration;

/// A parsed `host:port` or `ssl:host:port` endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub tls: bool,
}

impl Endpoint {
    pub fn parse(input: &str) -> Result<Self, String> {
        let input = input.trim();
        if input.is_empty() {
            return Err("empty endpoint".to_string());
        }
        let (tls, rest) = if let Some(rest) = input.strip_prefix("ssl:") {
            (true, rest)
        } else if let Some(rest) = input.strip_prefix("tcp:") {
            (false, rest)
        } else {
            (false, input)
        };
        let (host, port) = match rest.rsplit_once(':') {
            Some((host, port)) if !host.is_empty() && !port.is_empty() => (host, port),
            _ => {
                return Err(format!(
                    "invalid endpoint '{input}' (expected host:port or ssl:host:port)"
                ))
            }
        };
        let port: u16 = port
            .parse()
            .map_err(|_| format!("invalid port in endpoint '{input}'"))?;
        Ok(Self {
            host: host.to_string(),
            port,
            tls,
        })
    }

    pub fn authority(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    pub fn display(&self) -> String {
        if self.tls {
            format!("ssl:{}", self.authority())
        } else {
            self.authority()
        }
    }
}

/// TLS policy for an upstream (`target`/`altserver`) connection.
#[derive(Debug, Clone, Default)]
pub struct UpstreamTls {
    /// PEM file containing the CA (or a self-signed server certificate) to trust.
    pub ca: Option<String>,
    /// Accept any server certificate. Intended for lab/test deployments only.
    pub insecure: bool,
    /// Optional CRL enforced after the CA or pin check accepts the chain.
    pub crl: Option<Arc<CrlStore>>,
}

static CRYPTO: Once = Once::new();

pub fn install_crypto() {
    CRYPTO.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// One live connection used by a proxy or broker.
pub enum Connection {
    Plain(TcpStream),
    ServerTls(Box<rustls::StreamOwned<rustls::ServerConnection, TcpStream>>),
    ClientTls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
    Stdio {
        input: io::Stdin,
        output: io::Stdout,
    },
}

impl Connection {
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        match self {
            Connection::Plain(s) => s.set_read_timeout(timeout),
            Connection::ServerTls(s) => s.sock.set_read_timeout(timeout),
            Connection::ClientTls(s) => s.sock.set_read_timeout(timeout),
            Connection::Stdio { .. } => Ok(()),
        }
    }

    pub fn set_nodelay(&self, value: bool) -> io::Result<()> {
        match self {
            Connection::Plain(s) => s.set_nodelay(value),
            Connection::ServerTls(s) => s.sock.set_nodelay(value),
            Connection::ClientTls(s) => s.sock.set_nodelay(value),
            Connection::Stdio { .. } => Ok(()),
        }
    }

    /// Half-close the write side of a plain TCP connection so the peer sees
    /// EOF while we keep reading its response. TLS streams cannot be
    /// half-closed safely; this returns false for them.
    pub fn shutdown_write(&self) -> bool {
        match self {
            Connection::Plain(socket) => socket.shutdown(Shutdown::Write).is_ok(),
            Connection::ServerTls(_) | Connection::ClientTls(_) | Connection::Stdio { .. } => false,
        }
    }

    /// A clone of the underlying socket, if this is a network connection.
    /// The clone is used only to shutdown both directions when one relay thread
    /// finishes.
    pub fn socket_clone(&self) -> Option<TcpStream> {
        match self {
            Connection::Plain(s) => s.try_clone().ok(),
            Connection::ServerTls(s) => s.sock.try_clone().ok(),
            Connection::ClientTls(s) => s.sock.try_clone().ok(),
            Connection::Stdio { .. } => None,
        }
    }

    /// True for a connection whose transport is TLS, in either direction.
    pub fn is_tls(&self) -> bool {
        matches!(
            self,
            Connection::ServerTls(_) | Connection::ClientTls(_)
        )
    }

    /// The authenticated peer leaf certificate, when this is a TLS server
    /// connection and the client presented one. The handshake must have
    /// completed (normally by reading or writing a frame) before this returns
    /// a certificate.
    pub fn peer_certificate(&self) -> Option<&[u8]> {
        match self {
            Connection::ServerTls(s) => s
                .conn
                .peer_certificates()
                .and_then(|certs| certs.first())
                .map(|cert| cert.as_ref()),
            _ => None,
        }
    }
}

impl Read for Connection {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Connection::Plain(s) => s.read(buf),
            Connection::ServerTls(s) => s.read(buf),
            Connection::ClientTls(s) => s.read(buf),
            Connection::Stdio { input, .. } => input.read(buf),
        }
    }
}

impl Write for Connection {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Connection::Plain(s) => s.write(buf),
            Connection::ServerTls(s) => s.write(buf),
            Connection::ClientTls(s) => s.write(buf),
            Connection::Stdio { output, .. } => output.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Connection::Plain(s) => s.flush(),
            Connection::ServerTls(s) => s.flush(),
            Connection::ClientTls(s) => s.flush(),
            Connection::Stdio { output, .. } => output.flush(),
        }
    }
}

/// Read exactly one frame. `Ok(None)` means a clean close.
pub fn read_frame(stream: &mut impl Read) -> io::Result<Option<Message>> {
    decode(stream)
}

/// Result of polling one frame from a [`FrameStream`].
#[derive(Debug)]
pub enum Poll {
    Frame(Message),
    /// No complete frame is available yet; the stream is still open.
    Idle,
    Closed,
}

/// Buffered frame reader that survives short read timeouts.
///
/// A proxy must watch both directions at once. Using tiny read timeouts plus a
/// persistent byte buffer gives a small event loop without threads, and keeps
/// TLS connections on a single `rustls` state machine.
pub struct FrameStream {
    conn: Connection,
    buffer: Vec<u8>,
    /// Decompressed bytes waiting to be parsed when transport compression is
    /// active. Empty in the normal uncompressed case.
    decoded: Vec<u8>,
    closed: bool,
    inflater: Option<RawInflate>,
    deflater: Option<RawDeflate>,
}

/// Bound the amount of decompressed but not yet parsed data. A single p4 frame
/// can be large, but peers normally chunk file bodies at 64 KiB; this limit
/// still leaves ample headroom while preventing a small compressed input from
/// expanding without bound.
pub const MAX_DECOMPRESSED_BUFFER: usize = 64 * 1024 * 1024;

/// Feed compressed input in small slices so a single expansion bomb cannot
/// allocate far beyond the bound before it is rejected.
fn feed_bounded(
    inflater: &mut RawInflate,
    data: &[u8],
    out: &mut Vec<u8>,
) -> io::Result<()> {
    for chunk in data.chunks(4096) {
        inflater.feed(chunk, out)?;
        if out.len() > MAX_DECOMPRESSED_BUFFER {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "compressed stream expands beyond the permitted buffer",
            ));
        }
    }
    Ok(())
}

impl FrameStream {
    pub fn half_close_write(&self) -> bool {
        self.conn.shutdown_write()
    }

    pub fn new(conn: Connection) -> Self {
        Self {
            conn,
            buffer: Vec::new(),
            decoded: Vec::new(),
            closed: false,
            inflater: None,
            deflater: None,
        }
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.conn.set_read_timeout(timeout)
    }

    /// True once the peer has switched its side of this connection to
    /// transport compression (`func=compress1` / `func=compress2`).
    pub fn is_compressed_in(&self) -> bool {
        self.inflater.is_some()
    }

    /// True once this side of the connection has switched to transport
    /// compression.
    pub fn is_compressed_out(&self) -> bool {
        self.deflater.is_some()
    }

    /// Switch the *read* side to raw DEFLATE. The caller must have just
    /// consumed a `compress1`/`compress2` marker frame; any bytes already
    /// buffered after it belong to the compressed stream.
    pub fn enable_decompression(&mut self) -> io::Result<()> {
        if self.inflater.is_some() {
            return Ok(());
        }
        let mut inflater = RawInflate::new();
        if !self.buffer.is_empty() {
            let pending = std::mem::take(&mut self.buffer);
            feed_bounded(&mut inflater, &pending, &mut self.decoded)?;
        }
        self.inflater = Some(inflater);
        Ok(())
    }

    /// Switch the *write* side to raw DEFLATE. This writes a `compress1`
    /// marker first, exactly like the reference server/proxy, then compresses
    /// every later frame with a sync flush per frame to preserve latency.
    pub fn enable_compression(&mut self) -> io::Result<()> {
        if self.deflater.is_some() {
            return Ok(());
        }
        let mut marker = Message::new();
        marker.put("func", "compress1");
        write_frame(&mut self.conn, &marker)?;
        self.deflater = Some(RawDeflate::new());
        Ok(())
    }

    pub fn write(&mut self, msg: &Message) -> io::Result<()> {
        if let Some(deflater) = &mut self.deflater {
            let frame = encode(msg);
            let mut compressed = Vec::new();
            deflater.compress(&frame, &mut compressed);
            self.conn.write_all(&compressed)?;
            self.conn.flush()
        } else {
            write_frame(&mut self.conn, msg)
        }
    }

    /// Send a TLS close_notify and flush it. Plain connections are a no-op.
    /// Test harnesses and orderly shutdown paths use this so the peer sees a
    /// clean TLS end instead of an unexpected EOF.
    pub fn send_tls_close_notify(&mut self) -> io::Result<()> {
        match &mut self.conn {
            Connection::ClientTls(stream) => {
                stream.conn.send_close_notify();
                stream.flush()
            }
            Connection::ServerTls(stream) => {
                stream.conn.send_close_notify();
                stream.flush()
            }
            Connection::Plain(_) | Connection::Stdio { .. } => Ok(()),
        }
    }

    /// Read one frame if enough bytes are available. On a timeout this returns
    /// [`Poll::Idle`] without discarding a partial frame.
    pub fn poll(&mut self) -> io::Result<Poll> {
        loop {
            if let Some(frame) = take_frame(&mut self.decoded)? {
                return Ok(Poll::Frame(frame));
            }
            if self.inflater.is_none() {
                if let Some(frame) = take_frame(&mut self.buffer)? {
                    return Ok(Poll::Frame(frame));
                }
            }
            if self.closed {
                if self.inflater.is_some() {
                    // p4 streams end with a sync flush rather than a final
                    // DEFLATE block, so leftover bits/bytes at close are
                    // expected. Any complete frame has already been returned.
                    return Ok(Poll::Closed);
                }
                if self.buffer.is_empty() {
                    return Ok(Poll::Closed);
                }
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "peer closed in the middle of a frame",
                ));
            }
            let mut chunk = [0u8; 64 * 1024];
            match self.conn.read(&mut chunk) {
                Ok(0) => {
                    self.closed = true;
                }
                Ok(n) => {
                    if let Some(inflater) = &mut self.inflater {
                        feed_bounded(inflater, &chunk[..n], &mut self.decoded)?;
                    } else {
                        self.buffer.extend_from_slice(&chunk[..n]);
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(Poll::Idle)
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }

    /// Block until a frame arrives or the peer closes.
    pub fn next_blocking(&mut self) -> io::Result<Option<Message>> {
        loop {
            match self.poll()? {
                Poll::Frame(frame) => return Ok(Some(frame)),
                Poll::Idle => continue,
                Poll::Closed => return Ok(None),
            }
        }
    }

}

/// Remove one complete frame from the front of `buffer`.
fn take_frame(buffer: &mut Vec<u8>) -> io::Result<Option<Message>> {
    if buffer.len() < 5 {
        return Ok(None);
    }
    let header = &buffer[..5];
    let checksum = header[1] ^ header[2] ^ header[3] ^ header[4];
    if checksum != header[0] {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "packet checksum mismatch",
        ));
    }
    let len = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
    if len > MAX_FRAME_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "wire frame exceeds the maximum permitted size",
        ));
    }
    if buffer.len() < 5 + len {
        return Ok(None);
    }
    let body = buffer[5..5 + len].to_vec();
    buffer.drain(..5 + len);
    Ok(Some(parse_body(&body)))
}

/// Write one frame and flush it.
pub fn write_frame(stream: &mut impl Write, msg: &Message) -> io::Result<()> {
    stream.write_all(&encode(msg))?;
    stream.flush()
}

// ---------------------------------------------------------------------------
// Raw DEFLATE (RFC 1951) for the p4 transport compression layer.
//
// The official client and server switch to compression by sending a frame with
// `func=compress1` (or `compress2`) and then continue with a raw DEFLATE
// stream in that direction. Observed on the wire against p4 2025.2 and p4d
// 2025.2 (both markers are accepted by both peers; the two names differ only
// in who initiates the switch). Frames inside the compressed stream keep the
// normal p4 framing, so the relay can keep decoding and re-encoding frames.
//
// ForceCraft keeps this implementation dependency-free: `std` only, with a
// small fixed-Huffman/LZ77 encoder for the proxy's outbound link.
// ---------------------------------------------------------------------------

const DEFLATE_WSIZE: usize = 32 * 1024;

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
    131, 163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
    13, 13,
];

fn deflate_error(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

#[derive(Clone)]
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> io::Result<Self> {
        let mut counts = [0u16; 16];
        for &length in lengths {
            if length > 15 {
                return Err(deflate_error("invalid Huffman code length"));
            }
            if length > 0 {
                counts[length as usize] += 1;
            }
        }
        let mut left: i32 = 1;
        for count in counts.iter().skip(1) {
            left <<= 1;
            left -= *count as i32;
            if left < 0 {
                return Err(deflate_error("over-subscribed Huffman code"));
            }
        }
        let mut offsets = [0u16; 16];
        for length in 1..15 {
            offsets[length + 1] = offsets[length] + counts[length];
        }
        let total: usize = lengths.iter().filter(|&&length| length > 0).count();
        let mut symbols = vec![0u16; total];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length > 0 {
                let slot = &mut offsets[length as usize];
                symbols[*slot as usize] = symbol as u16;
                *slot += 1;
            }
        }
        Ok(Self { counts, symbols })
    }

    /// Decode one symbol. `Ok(None)` means the input ended in the middle of a
    /// code; the caller restores its saved bit position and waits for more.
    fn decode(&self, inflate: &mut RawInflate) -> io::Result<Option<u16>> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: usize = 0;
        for length in 1..=15 {
            let Some(bit) = inflate.take(1) else {
                return Ok(None);
            };
            code |= bit as i32;
            let count = self.counts[length] as i32;
            if code - first < count {
                return Ok(Some(self.symbols[index + (code - first) as usize]));
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(deflate_error("invalid Huffman code"))
    }
}

enum InflateState {
    Header,
    Stored {
        remaining: usize,
        done: bool,
    },
    Huffman {
        lit: Huffman,
        dist: Huffman,
        done: bool,
    },
    Done,
}

/// Streaming raw DEFLATE decoder.
pub struct RawInflate {
    input: Vec<u8>,
    pos: usize,
    bitbuf: u32,
    nbits: u32,
    window: Box<[u8]>,
    wpos: usize,
    wlen: usize,
    state: InflateState,
}

impl RawInflate {
    pub fn new() -> Self {
        Self {
            input: Vec::new(),
            pos: 0,
            bitbuf: 0,
            nbits: 0,
            window: vec![0u8; DEFLATE_WSIZE].into_boxed_slice(),
            wpos: 0,
            wlen: 0,
            state: InflateState::Header,
        }
    }

    /// Feed compressed bytes and append decompressed bytes to `out`.
    pub fn feed(&mut self, data: &[u8], out: &mut Vec<u8>) -> io::Result<()> {
        if !data.is_empty() {
            self.input.extend_from_slice(data);
        }
        self.run(out)?;
        if self.pos >= 4096 {
            self.input.drain(..self.pos);
            self.pos = 0;
        }
        Ok(())
    }

    fn save(&self) -> (usize, u32, u32) {
        (self.pos, self.bitbuf, self.nbits)
    }

    fn restore(&mut self, saved: (usize, u32, u32)) {
        self.pos = saved.0;
        self.bitbuf = saved.1;
        self.nbits = saved.2;
    }

    fn take(&mut self, bits: u32) -> Option<u32> {
        if bits == 0 {
            return Some(0);
        }
        while self.nbits < bits {
            if self.pos >= self.input.len() {
                return None;
            }
            self.bitbuf |= (self.input[self.pos] as u32) << self.nbits;
            self.pos += 1;
            self.nbits += 8;
        }
        let value = self.bitbuf & ((1u32 << bits) - 1);
        self.bitbuf >>= bits;
        self.nbits -= bits;
        Some(value)
    }

    fn align(&mut self) {
        let drop = self.nbits % 8;
        self.bitbuf >>= drop;
        self.nbits -= drop;
    }

    fn emit(&mut self, byte: u8, out: &mut Vec<u8>) {
        out.push(byte);
        self.window[self.wpos] = byte;
        self.wpos = (self.wpos + 1) & (DEFLATE_WSIZE - 1);
        if self.wlen < DEFLATE_WSIZE {
            self.wlen += 1;
        }
    }

    fn run(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        loop {
            match std::mem::replace(&mut self.state, InflateState::Header) {
                InflateState::Header => {
                    let saved = self.save();
                    let Some(header) = self.take(3) else {
                        self.restore(saved);
                        return Ok(());
                    };
                    let last = header & 1 != 0;
                    match (header >> 1) & 3 {
                        0 => {
                            self.align();
                            let Some(length) = self.take(16) else {
                                self.restore(saved);
                                return Ok(());
                            };
                            let Some(inverse) = self.take(16) else {
                                self.restore(saved);
                                return Ok(());
                            };
                            if (length ^ inverse) & 0xffff != 0xffff {
                                return Err(deflate_error("invalid stored block length"));
                            }
                            self.state = if length == 0 && last {
                                InflateState::Done
                            } else {
                                InflateState::Stored {
                                    remaining: length as usize,
                                    done: last,
                                }
                            };
                        }
                        1 => {
                            let (lit, dist) = fixed_tables();
                            self.state = InflateState::Huffman { lit, dist, done: last };
                        }
                        2 => {
                            match self.read_dynamic()? {
                                Some((lit, dist)) => {
                                    self.state = InflateState::Huffman { lit, dist, done: last }
                                }
                                None => {
                                    self.restore(saved);
                                    return Ok(());
                                }
                            }
                        }
                        _ => return Err(deflate_error("invalid DEFLATE block type")),
                    }
                }
                InflateState::Stored { remaining, done } => {
                    let mut left = remaining;
                    while left > 0 {
                        let Some(byte) = self.take(8) else {
                            self.state = InflateState::Stored {
                                remaining: left,
                                done,
                            };
                            return Ok(());
                        };
                        self.emit(byte as u8, out);
                        left -= 1;
                    }
                    self.state = if done {
                        InflateState::Done
                    } else {
                        InflateState::Header
                    };
                }
                InflateState::Huffman { lit, dist, done } => loop {
                    let saved = self.save();
                    let symbol = match lit.decode(self)? {
                        Some(symbol) => symbol,
                        None => {
                            self.restore(saved);
                            self.state = InflateState::Huffman { lit, dist, done };
                            return Ok(());
                        }
                    };
                    if symbol < 256 {
                        self.emit(symbol as u8, out);
                    } else if symbol == 256 {
                        self.state = if done {
                            InflateState::Done
                        } else {
                            InflateState::Header
                        };
                        break;
                    } else {
                        match self.decode_match(&dist, symbol, out)? {
                            true => {}
                            false => {
                                self.restore(saved);
                                self.state = InflateState::Huffman { lit, dist, done };
                                return Ok(());
                            }
                        }
                    }
                },
                InflateState::Done => return Ok(()),
            }
        }
    }

    fn decode_match(
        &mut self,
        distances: &Huffman,
        symbol: u16,
        out: &mut Vec<u8>,
    ) -> io::Result<bool> {
        if !(257..=285).contains(&symbol) {
            return Err(deflate_error("invalid DEFLATE length code"));
        }
        let index = (symbol - 257) as usize;
        let Some(extra) = self.take(LEN_EXTRA[index] as u32) else {
            return Ok(false);
        };
        let length = LEN_BASE[index] as usize + extra as usize;

        let Some(distance_symbol) = distances.decode(self)? else {
            return Ok(false);
        };
        if distance_symbol > 29 {
            return Err(deflate_error("invalid DEFLATE distance code"));
        }
        let distance_index = distance_symbol as usize;
        let Some(extra) = self.take(DIST_EXTRA[distance_index] as u32) else {
            return Ok(false);
        };
        let distance = DIST_BASE[distance_index] as usize + extra as usize;
        if distance > self.wlen {
            return Err(deflate_error("DEFLATE distance exceeds available history"));
        }
        for _ in 0..length {
            let index = (self.wpos + DEFLATE_WSIZE - distance) & (DEFLATE_WSIZE - 1);
            let byte = self.window[index];
            self.emit(byte, out);
        }
        Ok(true)
    }

    fn read_dynamic(&mut self) -> io::Result<Option<(Huffman, Huffman)>> {
        let Some(hlit) = self.take(5) else {
            return Ok(None);
        };
        let Some(hdist) = self.take(5) else {
            return Ok(None);
        };
        let Some(hclen) = self.take(4) else {
            return Ok(None);
        };
        let hlit = hlit as usize + 257;
        let hdist = hdist as usize + 1;
        let hclen = hclen as usize + 4;
        if hlit > 286 || hdist > 30 {
            return Err(deflate_error("invalid DEFLATE code counts"));
        }

        const ORDER: [usize; 19] = [
            16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
        ];
        let mut code_lengths = [0u8; 19];
        for &slot in ORDER.iter().take(hclen) {
            let Some(length) = self.take(3) else {
                return Ok(None);
            };
            code_lengths[slot] = length as u8;
        }
        let code_table = Huffman::new(&code_lengths)?;

        let total = hlit + hdist;
        let mut lengths = Vec::with_capacity(total);
        while lengths.len() < total {
            let Some(symbol) = code_table.decode(self)? else {
                return Ok(None);
            };
            match symbol {
                0..=15 => lengths.push(symbol as u8),
                16 => {
                    let Some(previous) = lengths.last().copied() else {
                        return Err(deflate_error("DEFLATE repeat without a previous length"));
                    };
                    let Some(repeat) = self.take(2) else {
                        return Ok(None);
                    };
                    for _ in 0..3 + repeat as usize {
                        if lengths.len() >= total {
                            return Err(deflate_error("DEFLATE code length overflow"));
                        }
                        lengths.push(previous);
                    }
                }
                17 => {
                    let Some(repeat) = self.take(3) else {
                        return Ok(None);
                    };
                    for _ in 0..3 + repeat as usize {
                        if lengths.len() >= total {
                            return Err(deflate_error("DEFLATE code length overflow"));
                        }
                        lengths.push(0);
                    }
                }
                18 => {
                    let Some(repeat) = self.take(7) else {
                        return Ok(None);
                    };
                    for _ in 0..11 + repeat as usize {
                        if lengths.len() >= total {
                            return Err(deflate_error("DEFLATE code length overflow"));
                        }
                        lengths.push(0);
                    }
                }
                _ => return Err(deflate_error("invalid DEFLATE code length symbol")),
            }
        }
        if lengths.len() != total {
            return Err(deflate_error("DEFLATE code length overrun"));
        }
        let lit = Huffman::new(&lengths[..hlit])?;
        let dist = Huffman::new(&lengths[hlit..])?;
        Ok(Some((lit, dist)))
    }
}

fn fixed_tables() -> (Huffman, Huffman) {
    let mut lit_lengths = [0u8; 288];
    for length in lit_lengths.iter_mut().take(144) {
        *length = 8;
    }
    for length in lit_lengths.iter_mut().take(256).skip(144) {
        *length = 9;
    }
    for length in lit_lengths.iter_mut().take(280).skip(256) {
        *length = 7;
    }
    for length in lit_lengths.iter_mut().skip(280) {
        *length = 8;
    }
    (
        Huffman::new(&lit_lengths).expect("fixed literal table"),
        Huffman::new(&[5u8; 32]).expect("fixed distance table"),
    )
}

struct BitWriter {
    out: Vec<u8>,
    buffer: u64,
    bits: u32,
}

impl BitWriter {
    fn new(capacity: usize) -> Self {
        Self {
            out: Vec::with_capacity(capacity),
            buffer: 0,
            bits: 0,
        }
    }

    fn write(&mut self, value: u32, count: u8) {
        if count == 0 {
            return;
        }
        let mask = if count >= 32 {
            u32::MAX
        } else {
            (1u32 << count) - 1
        };
        self.buffer |= ((value & mask) as u64) << self.bits;
        self.bits += count as u32;
        while self.bits >= 8 {
            self.out.push((self.buffer & 0xff) as u8);
            self.buffer >>= 8;
            self.bits -= 8;
        }
    }

    fn write_reversed(&mut self, code: u32, count: u8) {
        let mut reversed = 0u32;
        let mut code = code;
        for _ in 0..count {
            reversed = (reversed << 1) | (code & 1);
            code >>= 1;
        }
        self.write(reversed, count);
    }

    fn align(&mut self) {
        if self.bits > 0 {
            self.out.push((self.buffer & 0xff) as u8);
            self.buffer = 0;
            self.bits = 0;
        }
    }
}

fn write_symbol(writer: &mut BitWriter, symbol: u16) {
    let (code, count) = if symbol <= 143 {
        (0x30 + symbol as u32, 8u8)
    } else if symbol <= 255 {
        (0x190 + (symbol as u32 - 144), 9)
    } else if symbol <= 279 {
        (symbol as u32 - 256, 7)
    } else {
        (0xC0 + (symbol as u32 - 280), 8)
    };
    writer.write_reversed(code, count);
}

fn length_code(length: usize) -> (usize, u8, u32) {
    for index in 0..LEN_BASE.len() {
        let extra = LEN_EXTRA[index];
        let top = LEN_BASE[index] as usize + ((1usize << extra) - 1);
        if length <= top {
            return (
                index,
                extra,
                (length - LEN_BASE[index] as usize) as u32,
            );
        }
    }
    (28, 0, 0)
}

fn distance_code(distance: usize) -> (usize, u8, u32) {
    for index in 0..DIST_BASE.len() {
        let extra = DIST_EXTRA[index];
        let top = DIST_BASE[index] as usize + ((1usize << extra) - 1);
        if distance <= top {
            return (
                index,
                extra,
                (distance - DIST_BASE[index] as usize) as u32,
            );
        }
    }
    (29, 13, 0)
}

/// Minimal raw DEFLATE encoder: one fixed-Huffman block per frame, greedy LZ77
/// matches within the frame, then a Z_SYNC_FLUSH-style empty stored block so
/// the peer can parse the frame immediately. It is intentionally not a
/// maximum-ratio compressor; it exists so the proxy can compress its own links
/// without adding a dependency.
pub struct RawDeflate;

impl RawDeflate {
    pub fn new() -> Self {
        Self
    }

    pub fn compress(&mut self, data: &[u8], out: &mut Vec<u8>) {
        let mut writer = BitWriter::new(data.len() / 2 + 16);
        // BFINAL=0, BTYPE=01 (fixed Huffman).
        writer.write(0, 1);
        writer.write(1, 2);

        const HASH_BITS: u32 = 15;
        const HASH_SIZE: usize = 1 << HASH_BITS;
        const MAX_CHAIN: usize = 48;
        let mut head = vec![u32::MAX; HASH_SIZE];
        let mut prev = vec![u32::MAX; data.len()];
        let hash = |position: usize| -> usize {
            let value = ((data[position] as u32) << 16)
                | ((data[position + 1] as u32) << 8)
                | data[position + 2] as u32;
            (value.wrapping_mul(2_654_435_761) >> (32 - HASH_BITS)) as usize
        };

        let mut position = 0usize;
        while position < data.len() {
            let mut best_length = 0usize;
            let mut best_distance = 0usize;
            if position + 2 < data.len() {
                let mut candidate = head[hash(position)];
                let mut chain = 0usize;
                while candidate != u32::MAX && chain < MAX_CHAIN {
                    let candidate_index = candidate as usize;
                    let distance = position - candidate_index;
                    if distance > DEFLATE_WSIZE {
                        break;
                    }
                    let mut length = 0usize;
                    while length < 258
                        && position + length < data.len()
                        && data[candidate_index + length] == data[position + length]
                    {
                        length += 1;
                    }
                    if length > best_length {
                        best_length = length;
                        best_distance = distance;
                        if length >= 258 {
                            break;
                        }
                    }
                    candidate = prev[candidate_index];
                    chain += 1;
                }
            }

            if best_length >= 3 {
                let (index, extra, value) = length_code(best_length);
                write_symbol(&mut writer, 257 + index as u16);
                writer.write(value, extra);
                let (index, extra, value) = distance_code(best_distance);
                writer.write_reversed(index as u32, 5);
                writer.write(value, extra);

                let end = (position + best_length).min(data.len());
                let insert_end = end.min(data.len().saturating_sub(2));
                let mut insert = position;
                while insert < insert_end {
                    let slot = hash(insert);
                    prev[insert] = head[slot];
                    head[slot] = insert as u32;
                    insert += 1;
                }
                position = end;
            } else {
                write_symbol(&mut writer, data[position] as u16);
                if position + 2 < data.len() {
                    let slot = hash(position);
                    prev[position] = head[slot];
                    head[slot] = position as u32;
                }
                position += 1;
            }
        }

        // End of block.
        write_symbol(&mut writer, 256);
        // Z_SYNC_FLUSH: empty stored block so every frame is independently
        // decodable by the peer.
        writer.write(0, 1);
        writer.write(0, 2);
        writer.align();
        writer.out.extend_from_slice(&[0x00, 0x00, 0xff, 0xff]);
        out.extend_from_slice(&writer.out);
    }
}

/// Shutdown helper shared by both directions of a relayed connection.
#[derive(Default)]
pub struct SocketCloser {
    sockets: Vec<TcpStream>,
}

impl Clone for SocketCloser {
    fn clone(&self) -> Self {
        Self {
            sockets: self.sockets.iter().filter_map(|s| s.try_clone().ok()).collect(),
        }
    }
}

impl SocketCloser {
    pub fn new(sockets: impl IntoIterator<Item = TcpStream>) -> Self {
        Self {
            sockets: sockets.into_iter().collect(),
        }
    }

    pub fn close(&self) {
        for socket in &self.sockets {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }
}

pub fn connect_endpoint(endpoint: &Endpoint, tls: &UpstreamTls) -> Result<Connection, String> {
    install_crypto();
    let tcp = TcpStream::connect((endpoint.host.as_str(), endpoint.port))
        .map_err(|e| format!("connect {}: {e}", endpoint.display()))?;
    tcp.set_nodelay(true).ok();
    tcp.set_read_timeout(Some(Duration::from_secs(120))).ok();
    tcp.set_write_timeout(Some(Duration::from_secs(120))).ok();

    if !endpoint.tls {
        return Ok(Connection::Plain(tcp));
    }

    let config = client_tls_config(tls)?;
    let server_name = ServerName::try_from(endpoint.host.clone())
        .map_err(|_| format!("invalid TLS server name '{}'", endpoint.host))?;
    let connection = ClientConnection::new(Arc::new(config), server_name)
        .map_err(|e| format!("TLS setup failed: {e}"))?;
    let mut stream = rustls::StreamOwned::new(connection, tcp);
    stream
        .flush()
        .map_err(|e| format!("TLS handshake with {} failed: {e}", endpoint.display()))?;
    Ok(Connection::ClientTls(Box::new(stream)))
}

fn client_tls_config(tls: &UpstreamTls) -> Result<ClientConfig, String> {
    if let Some(ca_path) = &tls.ca {
        let certs = load_certs(ca_path)?;
        let mut roots = RootCertStore::empty();
        let (added, _) = roots.add_parsable_certificates(certs.clone());
        if added == 0 {
            return Err(format!("no usable CA certificates in {ca_path}"));
        }
        let inner = WebPkiServerVerifier::builder(Arc::new(roots))
            .build()
            .map_err(|e| format!("build upstream certificate verifier: {e}"))?;
        let verifier: Arc<dyn ServerCertVerifier> = Arc::new(TrustedOrPinned {
            inner,
            pinned: certs,
        });
        let verifier = match &tls.crl {
            Some(crl) => Arc::new(CrlServerVerifier::new(verifier, Arc::clone(crl))),
            None => verifier,
        };
        return Ok(ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth());
    }
    if tls.insecure {
        let verifier: Arc<dyn ServerCertVerifier> = Arc::new(AcceptAnyCert);
        let verifier = match &tls.crl {
            Some(crl) => Arc::new(CrlServerVerifier::new(verifier, Arc::clone(crl))),
            None => verifier,
        };
        return Ok(ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth());
    }
    Err("ssl: upstream requires --ssl-ca <pem> (or --ssl-insecure for a test server)"
        .to_string())
}

#[derive(Debug)]
struct AcceptAnyCert;

impl ServerCertVerifier for AcceptAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Trust a normal CA-signed chain, but also allow an exact self-signed
/// certificate supplied with `--ssl-ca`. The reference p4 client pins
/// self-signed certificates by fingerprint rather than requiring a CA bit and
/// a matching DNS/IP SAN, so this keeps CA mode usable with a local server.
#[derive(Debug)]
struct TrustedOrPinned {
    inner: Arc<WebPkiServerVerifier>,
    pinned: Vec<CertificateDer<'static>>,
}

impl ServerCertVerifier for TrustedOrPinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        ) {
            Ok(verified) => Ok(verified),
            Err(error) => {
                if self
                    .pinned
                    .iter()
                    .any(|cert| cert.as_ref() == end_entity.as_ref())
                {
                    Ok(ServerCertVerified::assertion())
                } else {
                    Err(error)
                }
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

fn load_certs(path: &str) -> Result<Vec<CertificateDer<'static>>, String> {
    let file = File::open(path).map_err(|e| format!("open {path}: {e}"))?;
    let certs = rustls_pemfile::certs(&mut BufReader::new(file))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("read certificates from {path}: {e}"))?;
    if certs.is_empty() {
        return Err(format!("no certificates found in {path}"));
    }
    Ok(certs)
}

/// Load the inbound TLS certificate/key pair used when clients connect with
/// `ssl:host:port` to the proxy or broker.
pub fn load_server_tls(
    cert_path: &str,
    key_path: &str,
) -> Result<Arc<rustls::ServerConfig>, String> {
    load_server_tls_with_client_ca(cert_path, key_path, None)
}

/// Load the inbound certificate/key pair and, when `client_ca` is set, require
/// a client certificate signed by that CA. The CA file must contain at least
/// one usable certificate; a missing, empty or malformed file fails closed
/// with the path in the error instead of silently disabling client auth.
pub fn load_server_tls_with_client_ca(
    cert_path: &str,
    key_path: &str,
    client_ca: Option<&str>,
) -> Result<Arc<rustls::ServerConfig>, String> {
    install_crypto();
    let certs = load_certs(cert_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(key_path) {
            if meta.permissions().mode() & 0o077 != 0 {
                crate::safe_eprintln!(
                    "warning: TLS private key {key_path} is accessible by group/others"
                );
            }
        }
    }
    let key = rustls_pemfile::private_key(&mut BufReader::new(
        File::open(key_path).map_err(|e| format!("open {key_path}: {e}"))?,
    ))
    .map_err(|e| format!("read private key from {key_path}: {e}"))?
    .ok_or_else(|| format!("no private key found in {key_path}"))?;
    let builder = rustls::ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS12]);
    let builder = match client_ca {
        Some(ca_path) => {
            let ca_certs = load_certs(ca_path)
                .map_err(|e| format!("client CA {ca_path}: {e}"))?;
            let mut roots = rustls::RootCertStore::empty();
            let (added, _) = roots.add_parsable_certificates(ca_certs);
            if added == 0 {
                return Err(format!(
                    "client CA {ca_path} contains no usable CA certificates"
                ));
            }
            let verifier = rustls::server::WebPkiClientVerifier::builder(Arc::new(roots))
                .build()
                .map_err(|e| format!("build client certificate verifier for {ca_path}: {e}"))?;
            builder.with_client_cert_verifier(verifier)
        }
        None => builder.with_no_client_auth(),
    };
    let config = builder
        .with_single_cert(certs, key)
        .map_err(|e| format!("TLS configuration: {e}"))?;
    Ok(Arc::new(config))
}

/// Wrap an accepted TCP socket in server-side TLS.
pub fn accept_tls(
    stream: TcpStream,
    config: Arc<rustls::ServerConfig>,
) -> Result<Connection, String> {
    install_crypto();
    let connection = rustls::ServerConnection::new(config)
        .map_err(|e| format!("TLS setup failed: {e}"))?;
    Ok(Connection::ServerTls(Box::new(rustls::StreamOwned::new(
        connection, stream,
    ))))
}

/// SHA-256 fingerprint of a DER certificate, in the familiar colon-hex form.
pub fn fingerprint(der: &[u8]) -> String {
    Sha256::digest(der)
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Read the first certificate from a PEM file and return its fingerprint.
pub fn pem_fingerprint(path: &str) -> Result<String, String> {
    let certs = load_certs(path)?;
    Ok(fingerprint(certs[0].as_ref()))
}

/// Re-exec the current binary detached. The caller must remove `-d` from the
/// child arguments; `FORCECRAFT_DAEMONIZED` prevents a fork bomb.
pub fn daemonize(args: &[String]) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut command = Command::new(exe);
    command
        .args(args)
        .env("FORCECRAFT_DAEMONIZED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    unsafe {
        use std::os::unix::process::CommandExt;
        command.pre_exec(|| {
            // New session, no controlling terminal, private default modes.
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            libc::umask(0o077);
            Ok(())
        });
    }
    command.spawn()?;
    Ok(())
}

pub fn daemonized() -> bool {
    std::env::var("FORCECRAFT_DAEMONIZED").is_ok()
}

/// Make stdin non-blocking for inetd mode so the relay can poll it alongside
/// the upstream socket instead of blocking before it reads the response.
pub fn set_stdin_nonblocking() {
    #[cfg(unix)]
    unsafe {
        libc::fcntl(0, libc::F_SETFL, libc::O_NONBLOCK);
    }
}

/// Restore the default SIGPIPE disposition so query output piped to `head`
/// exits quietly instead of panicking on a broken stdout.
pub fn reset_sigpipe() {
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

/// Resolve an environment variable that follows the reference client's naming.
///
/// The clean-room `FCC...` spelling takes precedence, so `env_p4("P4PORT")`
/// reads `FCCPORT` first and falls back to `P4PORT`. This keeps every
/// documented p4 variable interchangeable with its FCC variant while leaving
/// existing p4 setups untouched.
pub fn env_p4(name: &str) -> Option<String> {
    let suffix = name.strip_prefix("P4").unwrap_or(name);
    let fcc = format!("FCC{suffix}");
    for key in [&fcc, name] {
        if let Ok(value) = std::env::var(key) {
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

/// Simple shell-like splitter for `P4POPTIONS` / `P4BROKEROPTIONS`.
pub fn split_options(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            c if c.is_whitespace() => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Read a PEM private key/cert pair and print the certificate fingerprint.
pub fn print_cert_fingerprint(path: &str) -> Result<(), String> {
    let fp = pem_fingerprint(path)?;
    println!("{fp}");
    Ok(())
}

/// Ensure a directory exists and is private on Unix.
pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(path)?.permissions();
        permissions.set_mode(0o700);
        let _ = std::fs::set_permissions(path, permissions);
    }
    Ok(())
}

pub fn hostname() -> String {
    if let Ok(host) = std::env::var("HOSTNAME") {
        if !host.is_empty() {
            return host;
        }
    }
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "localhost".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from_hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&text[index..index + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn inflates_dynamic_huffman_stream() {
        // zlib, raw DEFLATE, level 6: 2120 bytes of repeated text -> 75 bytes.
        let compressed = from_hex(
            "edca411640301004d1bd53f4d5422682618844707a8f6be86dd58fa26af012d46541b5a4be896c\
             6c6c5fcb51b095a19bd026ab0b829d18cbbceeb04312deadeebee0ada7a5a5a5fda57d00",
        );
        let mut inflate = RawInflate::new();
        let mut out = Vec::new();
        inflate.feed(&compressed, &mut out).unwrap();
        let expected = {
            let mut data = Vec::new();
            for _ in 0..40 {
                data.extend_from_slice(b"hello deflate world\n");
            }
            for _ in 0..30 {
                data.extend_from_slice(b"the quick brown fox jumps over the lazy dog\n");
            }
            data
        };
        assert_eq!(out, expected);
    }

    #[test]
    fn inflates_stored_blocks() {
        // zlib, raw DEFLATE, level 0 (stored block).
        let compressed = from_hex(
            "0163009cff73746f72656420626c6f636b207465737420646174612030313233343536373839\
             73746f72656420626c6f636b20746573742064617461203031323334353637383973746f7265\
             6420626c6f636b207465737420646174612030313233343536373839",
        );
        let mut expected = Vec::new();
        for _ in 0..3 {
            expected.extend_from_slice(b"stored block test data 0123456789");
        }
        let mut inflate = RawInflate::new();
        let mut out = Vec::new();
        inflate.feed(&compressed, &mut out).unwrap();
        assert_eq!(out, expected);
    }

    #[test]
    fn deflate_roundtrips_varied_input() {
        let mut samples: Vec<Vec<u8>> = vec![
            Vec::new(),
            b"a".to_vec(),
            b"hello deflate world\n".repeat(500),
            (0..5000u32)
                .map(|index| (index.wrapping_mul(37) & 0xff) as u8)
                .collect(),
        ];
        let mut state = 0x1234_5678u32;
        let mut random = Vec::new();
        for _ in 0..20000 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            random.push((state >> 24) as u8);
        }
        samples.push(random);

        for sample in samples {
            let mut deflate = RawDeflate::new();
            let mut compressed = Vec::new();
            deflate.compress(&sample, &mut compressed);
            let mut inflate = RawInflate::new();
            let mut out = Vec::new();
            inflate.feed(&compressed, &mut out).unwrap();
            assert_eq!(out, sample);
        }
    }

    #[test]
    fn frame_stream_switches_to_compression() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();

        let messages: Vec<Message> = (0..5)
            .map(|index| {
                let mut message = Message::new();
                message
                    .put("func", "client-WriteFile")
                    .put("handle", "sync")
                    .put("data", vec![b'x' + index; 4096]);
                message
            })
            .collect();
        let expected = messages.clone();

        let emitter = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut frames = FrameStream::new(Connection::Plain(stream));
            frames.enable_compression().unwrap();
            for message in &messages {
                frames.write(message).unwrap();
            }
        });

        let stream = std::net::TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let mut frames = FrameStream::new(Connection::Plain(stream));
        let marker = frames.next_blocking().unwrap().unwrap();
        assert_eq!(marker.func(), Some("compress1"));
        frames.enable_decompression().unwrap();
        for expected in &expected {
            let received = frames.next_blocking().unwrap().unwrap();
            assert_eq!(&received, expected);
        }
        assert!(frames.next_blocking().unwrap().is_none());
        emitter.join().unwrap();
    }

    #[test]
    fn fcc_env_alias_wins_over_p4() {
        let p4 = "P4FCCTESTVALUE";
        let fcc = "FCCFCCTESTVALUE";
        std::env::set_var(p4, "from-p4");
        std::env::set_var(fcc, "from-fcc");
        assert_eq!(env_p4(p4).as_deref(), Some("from-fcc"));
        std::env::remove_var(fcc);
        assert_eq!(env_p4(p4).as_deref(), Some("from-p4"));
        std::env::remove_var(p4);
        assert_eq!(env_p4(p4), None);
    }

    #[test]
    fn parses_plain_and_tls_endpoints() {
        assert_eq!(
            Endpoint::parse("localhost:1666").unwrap(),
            Endpoint {
                host: "localhost".to_string(),
                port: 1666,
                tls: false
            }
        );
        assert_eq!(
            Endpoint::parse("ssl:reference.example.com:1667").unwrap(),
            Endpoint {
                host: "reference.example.com".to_string(),
                port: 1667,
                tls: true
            }
        );
        assert!(Endpoint::parse("localhost").is_err());
        assert!(Endpoint::parse("host:not-a-port").is_err());
    }

    #[test]
    fn splits_quoted_options() {
        assert_eq!(
            split_options("-p 1667 -v 'server=1' -L \"a b.log\""),
            vec!["-p", "1667", "-v", "server=1", "-L", "a b.log"]
        );
    }

    #[test]
    fn frame_stream_survives_split_reads() {
        use crate::protocol::encode;

        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let mut message = Message::new();
        message
            .put("", "//depot/file")
            .put("user", "alice")
            .put("func", "user-files");
        let bytes = encode(&message);

        let emitter = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.write_all(&bytes[..3]).unwrap();
            stream.flush().unwrap();
            std::thread::sleep(Duration::from_millis(20));
            stream.write_all(&bytes[3..]).unwrap();
        });

        let stream = std::net::TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(5)))
            .unwrap();
        let mut frames = FrameStream::new(Connection::Plain(stream));
        let received = loop {
            match frames.poll().unwrap() {
                Poll::Frame(message) => break message,
                Poll::Idle => continue,
                Poll::Closed => panic!("closed before a frame arrived"),
            }
        };
        assert_eq!(received, message);
        emitter.join().unwrap();
    }
}
