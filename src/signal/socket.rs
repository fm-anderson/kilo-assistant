use super::activation::GroupActivation;
use super::protocol::{
    read_rpc_response, read_signal_message_until, validate_send_response, write_signal_part,
    write_signal_reply,
};
use super::shutdown;
use crate::bot::Destination;
use crate::bot::{IncomingMessage, OutgoingMessage};
use crate::security::AuthorizationTransport;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{self, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

const INITIAL_RECONNECT_DELAY: Duration = Duration::from_secs(1);
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);
const RPC_TIMEOUT: Duration = Duration::from_secs(15);
const ATTACHMENT_TIMEOUT: Duration = Duration::from_secs(60);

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

pub(crate) fn run_socket_client(
    path: &Path,
    mut handle: impl FnMut(&IncomingMessage, &mut Session, bool) -> io::Result<OutgoingMessage>,
) -> io::Result<()> {
    // A daemon launched with -a already has an active account. Multi-account
    // daemons need SIGNAL_ACCOUNT to select which registered account sends.
    let stop = shutdown::install()?;
    let activation = GroupActivation::load()?;
    let account = activation.account();
    activation.log();

    let mut delay = INITIAL_RECONNECT_DELAY;
    while !shutdown::requested(Some(stop)) {
        match UnixStream::connect(path) {
            Ok(socket) => {
                eprintln!("Connected to Signal daemon");
                delay = INITIAL_RECONNECT_DELAY;
                match run_connection_until(socket, account, &activation, &mut handle, Some(stop)) {
                    Ok(()) if shutdown::requested(Some(stop)) => {}
                    Ok(()) => eprintln!("Signal daemon disconnected"),
                    Err(error) => eprintln!("Signal session ended: {error}"),
                }
            }
            Err(error) if retryable_connect_error(&error) => {
                eprintln!("Signal daemon unavailable: {error}");
            }
            Err(error) => return Err(error),
        }

        if shutdown::requested(Some(stop)) {
            break;
        }
        eprintln!("Reconnecting to Signal daemon in {}s", delay.as_secs());
        shutdown::wait(delay, stop);
        delay = next_reconnect_delay(delay);
    }
    eprintln!("Signal client shutdown complete");
    Ok(())
}

pub(super) fn run_connection_until(
    socket: UnixStream,
    account: Option<&str>,
    activation: &GroupActivation,
    handle: &mut impl FnMut(&IncomingMessage, &mut Session, bool) -> io::Result<OutgoingMessage>,
    stop: Option<&AtomicBool>,
) -> io::Result<()> {
    let mut session = Session {
        reader: BufReader::new(socket),
        account: account.map(str::to_owned),
        next_id: 1,
        pending: VecDeque::new(),
        broken: false,
        search_reacted: false,
    };
    let mut first = true;
    while !shutdown::requested(stop) {
        let mut incoming = if let Some(message) = session.pending.pop_front() {
            message
        } else {
            let old_timeout = session.reader.get_ref().read_timeout()?;
            if stop.is_some() {
                session
                    .reader
                    .get_ref()
                    .set_read_timeout(Some(shutdown::POLL_INTERVAL))?;
            }
            let result = read_signal_message_until(&mut session.reader, stop);
            if stop.is_some() {
                session.reader.get_ref().set_read_timeout(old_timeout)?;
            }
            let Some(message) = result? else {
                break;
            };
            message
        };
        if !activation.prepare(&mut incoming) {
            continue;
        }
        if shutdown::requested(stop) {
            break;
        }
        // Once admitted, finish the entire request, including send and feedback.
        let outgoing = handle(&incoming, &mut session, first)?;
        first = false;
        println!("Processed Signal message");
        let has_attachments = !outgoing.attachments.is_empty()
            || outgoing
                .followups
                .iter()
                .any(|part| !part.attachments.is_empty());
        let typing = has_attachments && session.typing(&incoming, false);
        let sent = session.send(&outgoing);
        if typing && !session.broken {
            session.typing(&incoming, true);
        }
        session.finish_feedback(&incoming);
        sent.map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("Send not acknowledged; reply will not be retried: {error}"),
            )
        })?;
        println!("Signal daemon acknowledged send");
        if session.broken {
            break;
        }
    }
    Ok(())
}

// One reader and request sequence for every operation on this connection.
pub(crate) struct Session {
    reader: BufReader<UnixStream>,
    account: Option<String>,
    next_id: u64,
    pending: VecDeque<IncomingMessage>,
    broken: bool,
    pub(super) search_reacted: bool,
}

impl Session {
    pub(super) fn exchange(
        &mut self,
        write: impl FnOnce(&mut UnixStream, Option<&str>, u64) -> io::Result<()>,
    ) -> io::Result<Value> {
        self.exchange_with_timeout(RPC_TIMEOUT, write)
    }

    pub(super) fn is_broken(&self) -> bool {
        self.broken
    }

    fn exchange_with_timeout(
        &mut self,
        timeout: Duration,
        write: impl FnOnce(&mut UnixStream, Option<&str>, u64) -> io::Result<()>,
    ) -> io::Result<Value> {
        if self.broken {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Signal session is unavailable",
            ));
        }
        let id = self.next_id;
        self.next_id += 1;
        let result = (|| {
            let old_read = self.reader.get_ref().read_timeout()?;
            let old_write = self.reader.get_ref().write_timeout()?;
            let timeout = Some(timeout);
            self.reader.get_ref().set_read_timeout(timeout)?;
            self.reader.get_ref().set_write_timeout(timeout)?;
            write(self.reader.get_mut(), self.account.as_deref(), id)?;
            let response = read_rpc_response(&mut self.reader, id, &mut self.pending)?;
            // A peer can close immediately after sending a complete response.
            // Failure to restore socket options must not invalidate that response.
            let read_restored = self.reader.get_ref().set_read_timeout(old_read);
            let write_restored = self.reader.get_ref().set_write_timeout(old_write);
            if read_restored.is_err() || write_restored.is_err() {
                self.broken = true;
                eprintln!(
                    "Signal socket options could not be restored; reconnecting after response"
                );
            }
            Ok(response)
        })();
        if result.is_err() {
            self.broken = true;
        }
        result
    }

    fn send(&mut self, outgoing: &OutgoingMessage) -> io::Result<()> {
        let response = self.exchange_with_timeout(
            send_timeout(&outgoing.attachments),
            |writer, account, id| write_signal_reply(writer, account, outgoing, id),
        )?;
        validate_send_response(&response)?;
        for part in &outgoing.followups {
            let response = self.exchange_with_timeout(
                send_timeout(&part.attachments),
                |writer, account, id| {
                    write_signal_part(
                        writer,
                        account,
                        &outgoing.destination,
                        &part.text,
                        &part.attachments,
                        id,
                    )
                },
            )?;
            validate_send_response(&response)?;
        }
        Ok(())
    }
}

fn send_timeout(attachments: &[String]) -> Duration {
    if attachments.is_empty() {
        RPC_TIMEOUT
    } else {
        ATTACHMENT_TIMEOUT
    }
}

impl AuthorizationTransport for Session {
    fn resolve_phone(&mut self, phone: &str) -> io::Result<Option<String>> {
        let response = self.exchange(|writer, account, id| {
            let mut params = json!({"recipient": [phone]});
            if let Some(account) = account {
                params["account"] = json!(account);
            }
            writeln!(
                writer,
                "{}",
                json!({"jsonrpc":"2.0", "id":id, "method":"getUserStatus", "params":params})
            )
        })?;
        if response.get("error").is_some() {
            return Ok(None);
        }
        Ok(resolved_uuid(&response["result"], phone))
    }

    fn welcome(&mut self, uuid: &str, text: &str) -> io::Result<()> {
        self.send(&OutgoingMessage {
            destination: Destination::Direct(uuid.to_owned()),
            text: text.to_owned(),
            attachments: Vec::new(),
            followups: Vec::new(),
        })
    }
}

pub(super) fn resolved_uuid(result: &Value, phone: &str) -> Option<String> {
    let rows = result.as_array()?;
    if rows.len() != 1 {
        return None;
    }
    let row = &rows[0];
    if row["recipient"].as_str() != Some(phone)
        || row["number"].as_str() != Some(phone)
        || row["isRegistered"].as_bool() != Some(true)
    {
        return None;
    }
    crate::security::canonical_uuid(row["uuid"].as_str()?)
}
