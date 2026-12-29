//! How little Linux lets wait in a connection.

use std::io;

use socket2::SockRef;

/// Has the system take more for a connection only while fewer than `bytes` of
/// what it took have not left yet. What has left and was not acknowledged is
/// not among them.
pub(crate) fn hold_back_no_more_than(bytes: u32, socket: &SockRef<'_>) -> io::Result<()> {
    socket.set_tcp_notsent_lowat(bytes)
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::net::{Ipv4Addr, TcpListener, TcpStream};

    use super::*;

    /// What the system takes for a connection whose other end takes nothing, if
    /// it is told to hold back no more than `limit`.
    fn taken(limit: Option<u32>) -> usize {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        // Taken over by the connections that come.
        SockRef::from(&listener)
            .set_recv_buffer_size(8 * 1024)
            .unwrap();
        let mut stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let _takes_nothing = listener.accept().unwrap();
        stream.set_nonblocking(true).unwrap();
        if let Some(limit) = limit {
            hold_back_no_more_than(limit, &SockRef::from(&stream)).unwrap();
        }
        let mut taken = 0;
        while let Ok(more) = stream.write(&[0; 1_000]) {
            taken += more;
        }
        taken
    }

    #[test]
    fn a_connection_that_does_not_move_is_given_little() {
        let limited = taken(Some(16 * 1024));
        let as_ever = taken(None);

        assert!(limited < 64 * 1024, "{limited}");
        assert!(as_ever > 4 * limited, "{as_ever}");
    }
}
