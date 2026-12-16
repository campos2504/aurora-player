//! Protocolo CASTV2: mensagens protobuf `CastMessage` com prefixo de tamanho (u32 big-endian).
//! Só o necessário: payloads em texto (JSON), codificados/decodificados à mão.

use anyhow::{Result, bail};

pub const NS_CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
pub const NS_HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
pub const NS_RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";
pub const NS_MEDIA: &str = "urn:x-cast:com.google.cast.media";

pub const SENDER_ID: &str = "sender-0";
pub const RECEIVER_ID: &str = "receiver-0";

/// Mensagens maiores que isso indicam fluxo corrompido.
const MAX_FRAME: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CastMessage {
    pub source: String,
    pub destination: String,
    pub namespace: String,
    pub payload: String,
}

impl CastMessage {
    pub fn new(destination: &str, namespace: &str, payload: String) -> Self {
        Self { source: SENDER_ID.into(), destination: destination.into(), namespace: namespace.into(), payload }
    }

    /// Mensagem pronta para o fio, já com o prefixo de tamanho.
    pub fn encode(&self) -> Vec<u8> {
        let mut body = Vec::with_capacity(self.payload.len() + 128);
        put_varint_field(&mut body, 1, 0); // protocol_version = CASTV2_1_0
        put_bytes_field(&mut body, 2, self.source.as_bytes());
        put_bytes_field(&mut body, 3, self.destination.as_bytes());
        put_bytes_field(&mut body, 4, self.namespace.as_bytes());
        put_varint_field(&mut body, 5, 0); // payload_type = STRING
        put_bytes_field(&mut body, 6, self.payload.as_bytes());
        let mut out = Vec::with_capacity(body.len() + 4);
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    /// Decodifica o corpo protobuf (sem o prefixo de tamanho).
    pub fn decode(mut buf: &[u8]) -> Result<Self> {
        let mut msg = CastMessage { source: String::new(), destination: String::new(), namespace: String::new(), payload: String::new() };
        while !buf.is_empty() {
            let key = get_varint(&mut buf)?;
            let (field, wire) = (key >> 3, key & 7);
            match wire {
                0 => {
                    get_varint(&mut buf)?;
                }
                1 => buf = buf.get(8..).ok_or_else(|| anyhow::anyhow!("campo truncado"))?,
                5 => buf = buf.get(4..).ok_or_else(|| anyhow::anyhow!("campo truncado"))?,
                2 => {
                    let len = get_varint(&mut buf)? as usize;
                    if len > buf.len() {
                        bail!("campo truncado");
                    }
                    let (data, rest) = buf.split_at(len);
                    buf = rest;
                    let text = || String::from_utf8_lossy(data).into_owned();
                    match field {
                        2 => msg.source = text(),
                        3 => msg.destination = text(),
                        4 => msg.namespace = text(),
                        6 => msg.payload = text(),
                        _ => {}
                    }
                }
                _ => bail!("tipo de campo protobuf inválido: {wire}"),
            }
        }
        Ok(msg)
    }
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn put_varint_field(out: &mut Vec<u8>, field: u64, v: u64) {
    put_varint(out, field << 3);
    put_varint(out, v);
}

fn put_bytes_field(out: &mut Vec<u8>, field: u64, data: &[u8]) {
    put_varint(out, (field << 3) | 2);
    put_varint(out, data.len() as u64);
    out.extend_from_slice(data);
}

fn get_varint(buf: &mut &[u8]) -> Result<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let Some((&b, rest)) = buf.split_first() else { bail!("varint truncado") };
        *buf = rest;
        v |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Ok(v);
        }
    }
    bail!("varint longo demais")
}

/// Junta bytes lidos aos pedaços (leituras com timeout) e devolve mensagens completas.
#[derive(Default)]
pub struct FrameReader {
    buf: Vec<u8>,
}

impl FrameReader {
    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    pub fn next_message(&mut self) -> Option<Result<CastMessage>> {
        let header: [u8; 4] = self.buf.get(..4)?.try_into().ok()?;
        let len = u32::from_be_bytes(header) as usize;
        if len > MAX_FRAME {
            return Some(Err(anyhow::anyhow!("mensagem grande demais ({len} bytes)")));
        }
        if self.buf.len() < 4 + len {
            return None;
        }
        let result = CastMessage::decode(&self.buf[4..4 + len]);
        self.buf.drain(..4 + len);
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_framing() {
        let msg = CastMessage::new("receiver-0", NS_RECEIVER, r#"{"type":"GET_STATUS","requestId":1}"#.repeat(10));
        let wire = msg.encode();
        let mut reader = FrameReader::default();
        // Chega em pedaços, como numa leitura com timeout.
        for chunk in wire.chunks(7) {
            assert!(reader.next_message().is_none());
            reader.push(chunk);
        }
        // Mensagem completa seguida do começo da próxima.
        reader.push(&wire[..10]);
        assert_eq!(reader.next_message().unwrap().unwrap(), msg);
        assert!(reader.next_message().is_none());
        reader.push(&wire[10..]);
        assert_eq!(reader.next_message().unwrap().unwrap(), msg);
    }

    #[test]
    fn decode_skips_unknown_fields() {
        // protocol_version=0, campo 7 (bytes) desconhecido, namespace.
        let body = [0x08, 0x00, 0x3a, 0x02, 0xff, 0xfe, 0x22, 0x01, b'x'];
        let msg = CastMessage::decode(&body).unwrap();
        assert_eq!(msg.namespace, "x");
        assert!(CastMessage::decode(&[0x22, 0x05, b'x']).is_err());
    }
}
