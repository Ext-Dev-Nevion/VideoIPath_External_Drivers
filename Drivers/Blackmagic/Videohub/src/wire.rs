use bytes::BytesMut;
use memchr::memchr;
use std::io::{Error, ErrorKind};
use tokio_util::codec::Decoder;

/// Preserve scan offsets across partial TCP reads. Leave subsequent blocks in the buffer.
#[derive(Default)]
pub struct Blocks {
    scanned: usize,
    line_start: usize,
}

impl Decoder for Blocks {
    type Item = String;
    type Error = Error;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<String>, Error> {
        const LIMIT: usize = 512 * 1024;
        loop {
            let Some(offset) = memchr(b'\n', &src[self.scanned..]) else {
                self.scanned = src.len();
                if self.scanned > LIMIT {
                    return Err(Error::new(ErrorKind::InvalidData, "block too large"));
                }
                return Ok(None);
            };
            let end = self.scanned + offset;
            if end >= LIMIT {
                return Err(Error::new(ErrorKind::InvalidData, "block too large"));
            }
            let line = &src[self.line_start..end];
            if line.is_empty() || line == b"\r" {
                let length = self.line_start;
                let block = src.split_to(end + 1);
                *self = Self::default();
                if length == 0 {
                    continue;
                }
                return std::str::from_utf8(&block[..length])
                    .map(|text| Some(text.to_owned()))
                    .map_err(|_| Error::new(ErrorKind::InvalidData, "invalid UTF-8"));
            }
            self.scanned = end + 1;
            self.line_start = self.scanned;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fragmented_utf8_crlf_and_multiple_blocks() {
        let mut codec = Blocks::default();
        let mut bytes = BytesMut::new();
        for byte in "\r\nINPUT LABELS:\r\n0 Ø ".bytes() {
            bytes.extend_from_slice(&[byte]);
            assert!(codec.decode(&mut bytes).unwrap().is_none());
        }
        bytes.extend_from_slice(b"\r\n\r\nACK\n\n");
        assert_eq!(
            codec.decode(&mut bytes).unwrap().unwrap().lines().nth(1),
            Some("0 Ø ")
        );
        assert_eq!(codec.decode(&mut bytes).unwrap().unwrap(), "ACK\n");
    }
    #[test]
    fn rejects_unterminated_oversized_block() {
        assert!(
            Blocks::default()
                .decode(&mut BytesMut::from(vec![b'x'; 512 * 1024 + 1].as_slice()))
                .is_err()
        );
    }
}
