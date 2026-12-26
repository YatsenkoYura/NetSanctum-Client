//! The encrypted link between two devices.
//!
//! A Noise XX handshake gives both sides the same secret transcript without any
//! prior key. Nobody can read the traffic, but a device in the middle could
//! still have been the other end; the short code both screens show rules that
//! out. Its two random halves are exchanged commit-then-reveal, so a device in
//! the middle cannot choose values until both codes match.

use sha2::{Digest, Sha256};
use snow::{Builder, TransportState};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::{AppError, AppResult};

const NOISE_PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const PROLOGUE: &[u8] = b"netsanctum-lan-v1";
/// The largest message Noise allows, tag included.
const MAX_FRAME: usize = 65_535;
/// Plaintext that fits one frame: the Noise tag and our kind byte come off.
pub const MAX_CHUNK: usize = MAX_FRAME - 16 - 1;

const KIND_CONTROL: u8 = 0;
const KIND_DATA: u8 = 1;

pub enum Frame {
    Control(Vec<u8>),
    Data(Vec<u8>),
}

fn network(error: impl std::fmt::Display) -> AppError {
    AppError::Internal(format!("Связь с устройством прервана: {error}"))
}

pub async fn write_raw<W: AsyncWrite + Unpin>(writer: &mut W, bytes: &[u8]) -> AppResult<()> {
    let length = u16::try_from(bytes.len()).map_err(network)?;
    writer
        .write_all(&length.to_be_bytes())
        .await
        .map_err(network)?;
    writer.write_all(bytes).await.map_err(network)
}

pub async fn read_raw<R: AsyncRead + Unpin>(reader: &mut R) -> AppResult<Vec<u8>> {
    let mut length = [0_u8; 2];
    reader.read_exact(&mut length).await.map_err(network)?;
    let mut bytes = vec![0_u8; usize::from(u16::from_be_bytes(length))];
    reader.read_exact(&mut bytes).await.map_err(network)?;
    Ok(bytes)
}

/// A key pair for [`handshake_as`]: the private half, then the public one.
pub fn generate_keys() -> AppResult<(Vec<u8>, Vec<u8>)> {
    let params = NOISE_PATTERN.parse().map_err(network)?;
    let keys = Builder::new(params).generate_keypair().map_err(network)?;
    Ok((keys.private, keys.public))
}

/// Run the handshake with keys made for this link alone. Returns the transport
/// keys and the transcript hash.
pub async fn handshake<S>(stream: &mut S, initiator: bool) -> AppResult<(TransportState, Vec<u8>)>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (private, _) = generate_keys()?;
    let (transport, transcript, _) = handshake_as(stream, initiator, &private, PROLOGUE).await?;
    Ok((transport, transcript))
}

/// The same with a lasting key of this device. The third value is the public
/// key of the other side, which it has proved to hold.
pub async fn handshake_as<S>(
    stream: &mut S,
    initiator: bool,
    private: &[u8],
    prologue: &[u8],
) -> AppResult<(TransportState, Vec<u8>, Vec<u8>)>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let params = NOISE_PATTERN.parse().map_err(network)?;
    let builder = Builder::new(params)
        .local_private_key(private)
        .map_err(network)?
        .prologue(prologue)
        .map_err(network)?;
    let mut state = if initiator {
        builder.build_initiator()
    } else {
        builder.build_responder()
    }
    .map_err(network)?;
    let mut buffer = vec![0_u8; MAX_FRAME];
    while !state.is_handshake_finished() {
        if state.is_my_turn() {
            let written = state.write_message(&[], &mut buffer).map_err(network)?;
            write_raw(stream, &buffer[..written]).await?;
        } else {
            let message = read_raw(stream).await?;
            state.read_message(&message, &mut buffer).map_err(network)?;
        }
    }
    let transcript = state.get_handshake_hash().to_vec();
    let theirs = state
        .get_remote_static()
        .ok_or_else(|| network("нет ключа устройства"))?
        .to_vec();
    let transport = state.into_transport_mode().map_err(network)?;
    Ok((transport, transcript, theirs))
}

fn seal(transport: &mut TransportState, kind: u8, payload: &[u8]) -> AppResult<Vec<u8>> {
    let mut plain = Vec::with_capacity(payload.len() + 1);
    plain.push(kind);
    plain.extend_from_slice(payload);
    let mut sealed = vec![0_u8; plain.len() + 16];
    let written = transport
        .write_message(&plain, &mut sealed)
        .map_err(network)?;
    sealed.truncate(written);
    Ok(sealed)
}

pub fn seal_control(transport: &mut TransportState, payload: &[u8]) -> AppResult<Vec<u8>> {
    seal(transport, KIND_CONTROL, payload)
}

pub fn seal_data(transport: &mut TransportState, payload: &[u8]) -> AppResult<Vec<u8>> {
    seal(transport, KIND_DATA, payload)
}

pub fn open(transport: &mut TransportState, sealed: &[u8]) -> AppResult<Frame> {
    let mut plain = vec![0_u8; sealed.len()];
    let length = transport
        .read_message(sealed, &mut plain)
        .map_err(network)?;
    plain.truncate(length);
    if plain.is_empty() {
        return Err(network("пустое сообщение"));
    }
    let kind = plain.remove(0);
    match kind {
        KIND_CONTROL => Ok(Frame::Control(plain)),
        KIND_DATA => Ok(Frame::Data(plain)),
        _ => Err(network("неизвестное сообщение")),
    }
}

pub fn commitment(nonce: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"netsanctum-lan-commit");
    hash.update(nonce);
    hash.finalize().into()
}

/// Six digits both screens show, from the transcript and both random halves.
pub fn pairing_code(transcript: &[u8], initiator_nonce: &[u8], responder_nonce: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(b"netsanctum-lan-code");
    for part in [transcript, initiator_nonce, responder_nonce] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part);
    }
    let digest = hash.finalize();
    let mut head = [0_u8; 8];
    head.copy_from_slice(&digest[..8]);
    let number = u64::from_be_bytes(head) % 1_000_000;
    format!("{:03} {:03}", number / 1000, number % 1000)
}
