//! Byte-stream adapter over a [`Session`]'s `FRAME_DATA` channel (§6.2).

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::mpsc;

use crate::gateway::session::Session;

/// Largest data-frame payload the C agent accepts: its reassembly buffer is
/// sized for 4 KB chunks (`HW_CHUNK` in `agent.h`). The stream carried over
/// the frames has no message boundaries, so chunking is invisible to both ends.
pub const AGENT_CHUNK: usize = 4096;

enum StreamItem {
    Data(Vec<u8>),
    Closed,
}

/// Cloneable handle for feeding inbound `FRAME_DATA` bytes into a [`StreamConn`].
#[derive(Clone)]
pub struct StreamFeeder {
    tx: mpsc::UnboundedSender<StreamItem>,
}

impl StreamFeeder {
    /// Hand one inbound `FRAME_DATA` payload to the [`StreamConn`] reader.
    pub fn feed(&self, data: &[u8]) {
        if !data.is_empty() {
            let _ = self.tx.send(StreamItem::Data(data.to_vec()));
        }
    }
}

/// Adapts a [`Session`]'s data channel to `AsyncRead + AsyncWrite` — the shape
/// the ubus client consumes (§6.2). The `Server`'s `on_data` handler routes
/// inbound payloads here via [`StreamConn::feed`] (or [`StreamFeeder::feed`]);
/// writes chunk outbound data into `AGENT_CHUNK`-sized `FRAME_DATA` frames.
pub struct StreamConn {
    session: Arc<Session>,
    tx: mpsc::UnboundedSender<StreamItem>,
    rx: mpsc::UnboundedReceiver<StreamItem>,
    buf: Vec<u8>,
    buf_pos: usize,
    eof: bool,
}

impl StreamConn {
    /// Create a new `StreamConn` bound to `session`. Automatically closes the
    /// read side cleanly when `session` terminates.
    pub fn new(session: Arc<Session>) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();

        let tx_close = tx.clone();
        let sess_close = Arc::clone(&session);
        tokio::spawn(async move {
            sess_close.wait_closed().await;
            let _ = tx_close.send(StreamItem::Closed);
        });

        Self {
            session,
            tx,
            rx,
            buf: Vec::new(),
            buf_pos: 0,
            eof: false,
        }
    }

    /// Return a cloneable [`StreamFeeder`] handle for feeding inbound data
    /// even after this `StreamConn` has been moved into an `AsyncRead`/`AsyncWrite`
    /// consumer.
    pub fn feeder(&self) -> StreamFeeder {
        StreamFeeder {
            tx: self.tx.clone(),
        }
    }

    /// Hand one inbound `FRAME_DATA` payload to the reader.
    pub fn feed(&self, data: &[u8]) {
        if !data.is_empty() {
            let _ = self.tx.send(StreamItem::Data(data.to_vec()));
        }
    }

    /// Reference to the underlying [`Session`].
    pub fn session(&self) -> &Arc<Session> {
        &self.session
    }
}

impl AsyncRead for StreamConn {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        read_buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if read_buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }

        // Drain any buffered remainder from a previously received frame first.
        if self.buf_pos < self.buf.len() {
            let avail = self.buf.len() - self.buf_pos;
            let n = avail.min(read_buf.remaining());
            read_buf.put_slice(&self.buf[self.buf_pos..self.buf_pos + n]);
            self.buf_pos += n;
            if self.buf_pos == self.buf.len() {
                self.buf.clear();
                self.buf_pos = 0;
            }
            return Poll::Ready(Ok(()));
        }

        if self.eof {
            return Poll::Ready(Ok(()));
        }

        loop {
            match self.rx.poll_recv(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) | Poll::Ready(Some(StreamItem::Closed)) => {
                    self.eof = true;
                    return Poll::Ready(Ok(()));
                }
                Poll::Ready(Some(StreamItem::Data(chunk))) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    let n = chunk.len().min(read_buf.remaining());
                    read_buf.put_slice(&chunk[..n]);
                    if n < chunk.len() {
                        self.buf = chunk;
                        self.buf_pos = n;
                    }
                    return Poll::Ready(Ok(()));
                }
            }
        }
    }
}

impl AsyncWrite for StreamConn {
    fn poll_write(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }

        let mut total = 0;
        for chunk in buf.chunks(AGENT_CHUNK) {
            match self.session.send(chunk) {
                Ok(()) => total += chunk.len(),
                Err(e) => {
                    if total > 0 {
                        return Poll::Ready(Ok(total));
                    }
                    return Poll::Ready(Err(io::Error::new(io::ErrorKind::BrokenPipe, e)));
                }
            }
        }
        Poll::Ready(Ok(total))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let _ = self.tx.send(StreamItem::Closed);
        Poll::Ready(Ok(()))
    }
}
