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
    let looked = socket.peek(buffer);
    take(looked, || socket.recv(buffer))
}

/// [`read`] for a socket with no one peer, which also tells the sender.
#[cfg(any(test, feature = "test-link"))]
pub(crate) fn read_from(
    socket: &UdpSocket,
    buffer: &mut [u8],
) -> io::Result<(usize, std::net::SocketAddr)> {
    let looked = socket.peek_from(buffer);
    take(looked, || socket.recv_from(buffer))
}

/// Reads after a look. A failure other than time running out, such as a
/// reset from a closed port, stays with the socket on Windows until a read
/// meets it, and every look fails until then. Linux forgets it once the look
/// has told it, so where the read finds nothing the look's failure stands,
/// up to one read timeout late. A datagram that arrives in that time is taken
/// instead: whoever sent it is there after all.
fn take<T>(looked: io::Result<T>, read: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let failed = match looked {
        Ok(_) => return read(),
        Err(error) if timed_out(&error) => return Err(error),
        Err(error) => error,
    };
    match read() {
        Err(error) if timed_out(&error) => Err(failed),
        read => read,
    }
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
                    let mut heard = Vec::new();
                    // What was sent is there to read once its sender is done.
                    loop {
                        let sent = sender.is_finished();
                        let read = if pair % 8 == 0 {
                            read(&near, &mut buffer)
                        } else {
                            read_from(&near, &mut buffer).map(|(length, _)| length)
                        };
                        match read {
                            Ok(length) => {
                                heard
                                    .push(u32::from_be_bytes(buffer[..length].try_into().unwrap()));
                            }
                            Err(error) if timed_out(&error) && sent => break,
                            Err(error) if timed_out(&error) => (),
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

    /// Nobody listens here, and unlike a port just given up, no other test's
    /// socket is given it.
    const CLOSED: &str = "127.0.0.1:1";

    fn near_and_far() -> (UdpSocket, UdpSocket) {
        let near = UdpSocket::bind("127.0.0.1:0").unwrap();
        near.set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        (near, UdpSocket::bind("127.0.0.1:0").unwrap())
    }

    /// Reads on past failures until a datagram comes.
    fn first(mut read: impl FnMut(&mut [u8]) -> io::Result<usize>) -> Vec<u8> {
        let mut buffer = [0; 16];
        let mut failures = Vec::new();
        loop {
            assert!(failures.len() < 20, "{failures:?}");
            match read(&mut buffer) {
                Ok(length) => return buffer[..length].to_vec(),
                Err(error) => failures.push(error),
            }
        }
    }

    /// Windows tells a socket with no one peer that what it sent met a
    /// closed port. A caller that reads on must get past it.
    #[test]
    fn a_reset_does_not_stop_the_reads_after_it() {
        let (near, far) = near_and_far();
        near.send_to(b"anyone?", CLOSED).unwrap();
        thread::sleep(Duration::from_millis(50));
        far.send_to(b"here", near.local_addr().unwrap()).unwrap();
        let heard = first(|buffer| read_from(&near, buffer).map(|(length, _)| length));
        assert_eq!(heard, b"here");
    }

    #[test]
    fn a_reset_from_the_peer_is_told_and_does_not_stop_the_reads_after_it() {
        let (near, far) = near_and_far();
        near.connect(CLOSED).unwrap();
        near.send(b"anyone?").unwrap();
        thread::sleep(Duration::from_millis(50));
        let error = read(&near, &mut [0; 16]).unwrap_err();
        assert!(!timed_out(&error), "{error}");
        near.connect(far.local_addr().unwrap()).unwrap();
        far.send_to(b"here", near.local_addr().unwrap()).unwrap();
        assert_eq!(first(|buffer| read(&near, buffer)), b"here");
    }
}
