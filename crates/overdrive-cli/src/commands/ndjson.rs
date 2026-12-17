//! Line-delimited JSON decoding for the streaming verbs.

use bytes::BytesMut;
use serde::de::DeserializeOwned;

use crate::http_client::CliError;

/// Buffers response chunks and yields one decoded `T` per complete NDJSON line.
pub(super) struct NdjsonLines<T> {
    buf: BytesMut,
    event_type: &'static str,
    _event: std::marker::PhantomData<T>,
}

impl<T: DeserializeOwned> NdjsonLines<T> {
    /// An empty decoder; `event_type` names `T` in the decode error.
    pub(super) fn new(event_type: &'static str) -> Self {
        Self { buf: BytesMut::new(), event_type, _event: std::marker::PhantomData }
    }

    /// Append the next chunk of the response body.
    pub(super) fn extend(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    /// The next complete line decoded, or `None` when the buffer holds no more.
    /// Empty lines are skipped.
    pub(super) fn next_event(&mut self) -> Result<Option<T>, CliError> {
        while let Some(newline) = self.buf.iter().position(|&b| b == b'\n') {
            let line = self.buf.split_to(newline + 1);
            let line = &line[..line.len() - 1];
            if line.is_empty() {
                continue;
            }
            let event = serde_json::from_slice(line).map_err(|e| CliError::BodyDecode {
                cause: format!(
                    "failed to deserialise NDJSON line as {}: {e}; line bytes: {}",
                    self.event_type,
                    String::from_utf8_lossy(line)
                ),
            })?;
            return Ok(Some(event));
        }
        Ok(None)
    }
}
