//! Reading a datagram socket that has a read timeout.
//!
//! On Windows the timeout cancels a read that is under way, and a datagram
//! that arrives at that moment is taken from the socket and lost: the read
//! says it timed out. So a datagram is waited for with a look, which leaves
//! it in the socket however the look ends, and only then taken.

use std::{io, net::UdpSocket};

/// Takes the next datagram, or fails as [`timed_out`] tells once the
/// socket's read timeout has passed. Every read of a socket with a timeout
/// goes through here. Only one thread at a time may read a socket this way.
pub(crate) fn read(socket: &UdpSocket, buffer: &mut [u8]) -> io::Result<usize> {
    socket.peek(buffer)?;
    socket.recv(buffer)
}

/// [`read`] for a socket with no one peer, which also tells the sender.
#[cfg(any(test, feature = "test-link"))]
pub(crate) fn read_from(
    socket: &UdpSocket,
    buffer: &mut [u8],
) -> io::Result<(usize, std::net::SocketAddr)> {
    socket.peek_from(buffer)?;
    socket.recv_from(buffer)
}

/// Whether a read only ran out of time. On Windows, std's sockets are
/// overlapped and the read timeout is `SO_RCVTIMEO`, which leaves a socket
/// whose read timed out in an indeterminate state: the cancelled read can
/// come back as `ERROR_IO_PENDING` (997) or `ERROR_OPERATION_ABORTED` (995)
/// instead of `WSAETIMEDOUT`, and it is still only a timeout.
pub(crate) fn timed_out(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    ) || (cfg!(windows) && matches!(error.raw_os_error(), Some(997 | 995)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{thread, time::Duration};

    #[test]
    #[cfg(windows)]
    fn a_cancelled_overlapped_read_is_a_timeout() {
        for code in [997, 995] {
            assert!(timed_out(&io::Error::from_raw_os_error(code)));
        }
        // A reset connection is not.
        assert!(!timed_out(&io::Error::from_raw_os_error(10054)));
    }

    /// Datagrams that arrive about as often as the reads time out. Plain
    /// `recv_from` loses about one in a thousand of these on Windows, and
    /// plain `recv` far fewer, so most of the pairs use the first.
    #[test]
    fn a_read_that_times_out_takes_no_datagram_with_it() {
        const SENT: u32 = 400;
        let pairs: Vec<_> = (0..32)
            .map(|pair| {
                thread::spawn(move || {
                    let near = UdpSocket::bind("127.0.0.1:0").unwrap();
                    let far = UdpSocket::bind("127.0.0.1:0").unwrap();
                    far.connect(near.local_addr().unwrap()).unwrap();
                    near.connect(far.local_addr().unwrap()).unwrap();
                    near.set_read_timeout(Some(Duration::from_millis(2)))
                        .unwrap();
                    let sender = thread::spawn(move || {
                        for number in 0..SENT {
                            far.send(&number.to_be_bytes()).unwrap();
                            thread::sleep(Duration::from_micros(u64::from(number * 7 % 40) * 100));
                        }
                        far
                    });
                    let mut buffer = [0; 16];
                    let mut quiet = 0;
                    let mut heard = Vec::new();
                    // A lost one never comes: give up after two seconds.
                    while heard.len() < SENT as usize && quiet < 1000 {
                        let read = if pair % 8 == 0 {
                            read(&near, &mut buffer)
                        } else {
                            read_from(&near, &mut buffer).map(|(length, _)| length)
                        };
                        match read {
                            Ok(length) => {
                                quiet = 0;
                                heard
                                    .push(u32::from_be_bytes(buffer[..length].try_into().unwrap()));
                            }
                            Err(error) if timed_out(&error) => quiet += 1,
                            Err(error) => panic!("{error}"),
                        }
                    }
                    drop(sender.join().unwrap());
                    heard
                })
            })
            .collect();
        for pair in pairs {
            assert_eq!(pair.join().unwrap(), (0..SENT).collect::<Vec<_>>());
        }
    }
}
