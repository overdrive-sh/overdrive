//! Tokio I/O over a hyper-upgraded connection.
//!
//! `hyper::upgrade::Upgraded` speaks hyper's own `rt::Read` / `rt::Write`;
//! the session's pumps speak tokio's `AsyncRead` / `AsyncWrite`. This is the
//! whole bridge, over hyper's safe `ReadBuf`, so the control-plane crate takes
//! no `hyper-util` runtime dependency for it.

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use hyper::upgrade::Upgraded;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// An upgraded connection as a tokio byte stream.
#[derive(Debug)]
pub(super) struct UpgradedIo {
    upgraded: Upgraded,
}

impl UpgradedIo {
    pub(super) const fn new(upgraded: Upgraded) -> Self {
        Self { upgraded }
    }
}

impl AsyncRead for UpgradedIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let mut raw = hyper::rt::ReadBuf::new(buf.initialize_unfilled());
        let polled = hyper::rt::Read::poll_read(Pin::new(&mut self.upgraded), cx, raw.unfilled());
        let read = raw.filled().len();
        match polled {
            Poll::Ready(Ok(())) => {
                buf.advance(read);
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
            Poll::Pending => Poll::Pending,
        }
    }
}

impl AsyncWrite for UpgradedIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        hyper::rt::Write::poll_write(Pin::new(&mut self.upgraded), cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        hyper::rt::Write::poll_flush(Pin::new(&mut self.upgraded), cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        hyper::rt::Write::poll_shutdown(Pin::new(&mut self.upgraded), cx)
    }
}
