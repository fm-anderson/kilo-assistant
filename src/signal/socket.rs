use super::protocol::{read_send_ack, read_signal_message, write_signal_reply};
use crate::bot::{IncomingMessage, OutgoingMessage};
use std::collections::VecDeque;
use std::io::{self, BufReader};
use std::os::unix::net::UnixStream;
use std::path::Path;

pub fn run_socket_client(
    path: &Path,
    mut handle: impl FnMut(&IncomingMessage) -> OutgoingMessage,
) -> io::Result<()> {
    let socket = UnixStream::connect(path)?;
    let mut reader = BufReader::new(socket);

    let mut next_request_id: u64 = 1;
    let mut pending = VecDeque::new();

    loop {
        let incoming = if let Some(message) = pending.pop_front() {
            message
        } else {
            let Some(message) = read_signal_message(&mut reader)? else {
                println!("Daemon disconnected");
                break;
            };

            message
        };

        let outgoing = handle(&incoming);

        println!("Destination: {:?}", outgoing.destination);
        println!("Reply: {}", outgoing.text);

        write_signal_reply(reader.get_mut(), "mock-account", &outgoing, next_request_id)?;
        read_send_ack(&mut reader, next_request_id, &mut pending)?;

        println!("Mock daemon acknowledged send");
        next_request_id += 1;
    }

    Ok(())
}
