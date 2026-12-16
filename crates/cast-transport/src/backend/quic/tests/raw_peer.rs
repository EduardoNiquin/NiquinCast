//! A client that speaks QUIC but none of this transport's rules: free to
//! open any stream, to end it any way, and to take what it is sent as it
//! pleases.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use quinn::{SendStream, TransportConfig, VarInt};
use tokio::runtime::Runtime;

use super::ROOMY;
use crate::backend::quic::link::SINGLE_MESSAGE_STREAM;
use crate::backend::quic::{Fingerprint, SERVER_NAME, tls};

pub(super) struct RawPeer {
    runtime: Runtime,
    connection: quinn::Connection,
    /// Kept so the connection stays up until the peer is dropped.
    endpoint: quinn::Endpoint,
}

impl RawPeer {
    /// Connects to the host that listens on `address` and proves `host`,
    /// running QUIC the way `transport` says.
    pub(super) fn connect(
        address: SocketAddr,
        host: Fingerprint,
        transport: Arc<TransportConfig>,
    ) -> Self {
        // The limits only shape how QUIC runs, which `transport` replaces.
        let (mut config, _refused) = tls::client(host, ROOMY).unwrap();
        config.transport_config(transport);

        // With a thread of its own, so that what the peer does keeps
        // travelling after the call that did it has returned.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let (endpoint, connection) = runtime.block_on(async {
            let any_port = SocketAddr::from(([0, 0, 0, 0], 0));
            let endpoint = quinn::Endpoint::client(any_port).unwrap();
            let connecting = endpoint.connect_with(config, address, SERVER_NAME);
            let connection = connecting.unwrap().await.unwrap();
            (endpoint, connection)
        });

        Self {
            runtime,
            connection,
            endpoint,
        }
    }

    /// Opens a stream and writes `bytes` on it.
    pub(super) fn open(&self, bytes: &[u8]) -> SendStream {
        self.runtime.block_on(async {
            let mut stream = self.connection.open_uni().await.unwrap();
            stream.write_all(bytes).await.unwrap();
            stream
        })
    }

    /// Sends a stream that holds `bytes` and nothing else.
    pub(super) fn stream(&self, bytes: &[u8]) {
        let mut stream = self.open(bytes);
        stream.finish().unwrap();
        // Until the host has all of it, so that streams arrive in order.
        let _ = self.runtime.block_on(stream.stopped());
    }

    /// Gives up `stream` half-way.
    pub(super) fn abandon(&self, mut stream: SendStream) {
        let _context = self.runtime.enter();
        stream.reset(VarInt::from_u32(0)).unwrap();
    }

    /// Leaves the way a dropped connection does: with no code and no reason.
    pub(super) fn vanish(self) {
        self.connection.close(VarInt::from_u32(0), b"");
        self.runtime.block_on(self.endpoint.wait_idle());
    }

    /// Sends as much as the host lets it, on as many streams as the host
    /// lets it open, for `duration`. Returns how many bytes the host let in.
    pub(super) fn send_all_it_can(&self, duration: Duration) -> usize {
        let let_in = Arc::new(AtomicUsize::new(0));
        self.runtime.block_on(async {
            let sending = tokio::spawn({
                let connection = self.connection.clone();
                let let_in = Arc::clone(&let_in);
                async move {
                    // One task for each stream: a stream that takes no more
                    // must not keep the others from being tried.
                    while let Ok(mut stream) = connection.open_uni().await {
                        let let_in = Arc::clone(&let_in);
                        tokio::spawn(async move {
                            while let Ok(taken) = stream.write(&[0; 4096]).await {
                                let_in.fetch_add(taken, Ordering::Relaxed);
                            }
                        });
                    }
                }
            });
            tokio::time::sleep(duration).await;
            sending.abort();
        });
        let_in.load(Ordering::Relaxed)
    }

    /// Takes the next stream the host opens, `pace` bytes every `interval`,
    /// and returns how many bytes it carried.
    pub(super) fn take_a_stream_slowly(&self, pace: usize, interval: Duration) -> usize {
        self.runtime.block_on(async {
            let mut stream = self.connection.accept_uni().await.unwrap();
            let mut part = vec![0; pace];
            let mut taken = 0;
            while let Some(len) = stream.read(&mut part).await.unwrap() {
                taken += len;
                tokio::time::sleep(interval).await;
            }
            taken
        })
    }

    /// Sends the host a little data every `interval` from now on, so that
    /// the connection never falls silent.
    pub(super) fn keep_talking(&self, interval: Duration) {
        let connection = self.connection.clone();
        self.runtime.spawn(async move {
            let Ok(mut stream) = connection.open_uni().await else {
                return;
            };
            // A message that never ends, which the unreliable class allows.
            let mut next = SINGLE_MESSAGE_STREAM;
            while stream.write_all(&[next]).await.is_ok() {
                next = 0;
                tokio::time::sleep(interval).await;
            }
        });
    }
}
