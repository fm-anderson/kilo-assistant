use super::activation::GroupActivation;
use super::protocol::{read_send_ack, read_signal_message, write_signal_reply};
use crate::bot::{IncomingMessage, OutgoingMessage};
use std::collections::VecDeque;
use std::io::{self, BufReader};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

const INITIAL_RECONNECT_DELAY: Duration = Duration::from_secs(1);
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);

pub(super) fn next_reconnect_delay(delay: Duration) -> Duration {
    delay.saturating_mul(2).min(MAX_RECONNECT_DELAY)
}

pub(super) fn retryable_connect_error(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::Interrupted
            | io::ErrorKind::TimedOut
            | io::ErrorKind::WouldBlock
    )
}

pub fn run_socket_client(
    path: &Path,
    mut handle: impl FnMut(&IncomingMessage) -> OutgoingMessage,
) -> io::Result<()> {
    // A daemon launched with -a already has an active account. Multi-account
    // daemons need SIGNAL_ACCOUNT to select which registered account sends.
    let account = match std::env::var("SIGNAL_ACCOUNT") {
        Ok(account) if !account.trim().is_empty() => Some(account),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "SIGNAL_ACCOUNT must not be empty when set",
            ));
        }
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => return Err(io::Error::new(io::ErrorKind::InvalidInput, error)),
    };

    let activation = GroupActivation::load()?;
    activation.log();

    let mut delay = INITIAL_RECONNECT_DELAY;
    loop {
        match UnixStream::connect(path) {
            Ok(socket) => {
                eprintln!("Connected to Signal daemon");
                delay = INITIAL_RECONNECT_DELAY;
                match run_connection(socket, account.as_deref(), &activation, &mut handle) {
                    Ok(()) => eprintln!("Signal daemon disconnected"),
                    Err(error) => eprintln!("Signal session ended: {error}"),
                }
            }
            Err(error) if retryable_connect_error(&error) => {
                eprintln!("Signal daemon unavailable: {error}");
            }
            Err(error) => return Err(error),
        }

        eprintln!("Reconnecting to Signal daemon in {}s", delay.as_secs());
        std::thread::sleep(delay);
        delay = next_reconnect_delay(delay);
    }
}

pub(super) fn run_connection(
    socket: UnixStream,
    account: Option<&str>,
    activation: &GroupActivation,
    handle: &mut impl FnMut(&IncomingMessage) -> OutgoingMessage,
) -> io::Result<()> {
    let mut reader = BufReader::new(socket);

    let mut next_request_id: u64 = 1;
    let mut pending = VecDeque::new();

    loop {
        let mut incoming = if let Some(message) = pending.pop_front() {
            message
        } else {
            let Some(message) = read_signal_message(&mut reader)? else {
                break;
            };

            message
        };

        if !activation.prepare(&mut incoming) {
            continue;
        }

        let outgoing = handle(&incoming);

        println!("Destination: {:?}", outgoing.destination);
        println!("Reply: {}", outgoing.text);

        write_signal_reply(reader.get_mut(), account, &outgoing, next_request_id).map_err(
            |error| {
                io::Error::new(
                    error.kind(),
                    format!("Send failed; reply will not be retried: {error}"),
                )
            },
        )?;
        if let Err(error) = read_send_ack(&mut reader, next_request_id, &mut pending) {
            if !pending.is_empty() {
                eprintln!(
                    "Discarding {} queued messages from ended session",
                    pending.len()
                );
            }
            return Err(io::Error::new(
                error.kind(),
                format!("Send not acknowledged; reply will not be retried: {error}"),
            ));
        }

        println!("Signal daemon acknowledged send");
        next_request_id += 1;
    }

    Ok(())
}
