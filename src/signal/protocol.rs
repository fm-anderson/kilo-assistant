use super::formatting::format_text;
use crate::bot::{Destination, IncomingMessage, Mention, OutgoingMessage};
use std::collections::VecDeque;
use std::io::{self, BufRead, Write};
use std::sync::atomic::AtomicBool;

use super::shutdown;

pub fn parse_signal_notification(raw: &str) -> Option<IncomingMessage> {
    let json: serde_json::Value = serde_json::from_str(raw).ok()?;

    if json.get("method")?.as_str()? != "receive" {
        return None;
    }

    let envelope = json.get("params")?.get("envelope")?;
    let data_message = envelope.get("dataMessage")?;

    let field = |key: &str| {
        envelope
            .get(key)
            .and_then(|value| value.as_str())
            .filter(|value| !value.trim().is_empty())
    };
    let source = field("source");
    let sender_phone = field("sourceNumber")
        .or_else(|| source.filter(|value| value.starts_with('+')))
        .map(str::to_owned);
    let sender_uuid = field("sourceUuid").map(str::to_owned);
    // Keep the existing recipient selection order independent of identity display.
    let sender = field("sourceNumber")
        .or(source)
        .or_else(|| field("sourceUuid"))?
        .to_string();

    let has_attachments = has_attachments(data_message);
    let text = match data_message.get("message").and_then(|value| value.as_str()) {
        Some(text) => text.to_owned(),
        None if has_attachments => String::new(),
        None => return None,
    };

    let group_id = data_message
        .get("groupInfo")
        .and_then(|group| group.get("groupId"))
        .and_then(|id| id.as_str())
        .map(|id| id.to_string());

    let mentions = data_message
        .get("mentions")
        .and_then(|value| value.as_array())
        .into_iter()
        .flatten()
        .filter_map(|mention| {
            Some(Mention {
                number: mention
                    .get("number")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned),
                start: usize::try_from(mention.get("start")?.as_u64()?).ok()?,
                length: usize::try_from(mention.get("length")?.as_u64()?).ok()?,
            })
        })
        .collect();

    Some(IncomingMessage {
        sender,
        timestamp: data_message
            .get("timestamp")
            .or_else(|| envelope.get("timestamp"))
            .and_then(|value| value.as_u64())
            .filter(|value| *value > 0 && *value <= i64::MAX as u64),
        sender_uuid,
        sender_phone,
        text,
        group_id,
        mentions,
        has_attachments,
    })
}

fn has_attachments(data: &serde_json::Value) -> bool {
    data.get("attachments")
        .and_then(|value| value.as_array())
        .is_some_and(|items| !items.is_empty())
}

fn is_supported_notification(json: &serde_json::Value) -> bool {
    json["method"] == "receive"
        && json
            .pointer("/params/envelope/dataMessage")
            .is_some_and(|data| {
                data.get("message")
                    .and_then(|value| value.as_str())
                    .is_some()
                    || has_attachments(data)
            })
}

// Bound allocation before parsing. Oversized or incomplete frames invalidate the
// connection. Callers must reconnect rather than interpret the remaining bytes.
pub(super) const MAX_RPC_FRAME_BYTES: usize = 256 * 1024;

fn read_frame(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    read_frame_until(reader, None)
}

fn read_frame_until(
    reader: &mut impl BufRead,
    stop: Option<&AtomicBool>,
) -> io::Result<Option<String>> {
    let mut bytes = Vec::new();
    loop {
        if shutdown::requested(stop) {
            return Ok(None);
        }
        let available = match reader.fill_buf() {
            Ok(available) => available,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error)
                if stop.is_some()
                    && matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
            {
                // Preserve partial frames across idle polling timeouts.
                continue;
            }
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            break;
        }
        let available = &available[..available.len().min(MAX_RPC_FRAME_BYTES + 1 - bytes.len())];
        let count = available
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(available.len(), |position| position + 1);
        bytes.extend_from_slice(&available[..count]);
        reader.consume(count);
        if bytes.len() > MAX_RPC_FRAME_BYTES || bytes.last() == Some(&b'\n') {
            break;
        }
    }
    if bytes.is_empty() {
        return Ok(None);
    }
    if bytes.len() > MAX_RPC_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Signal JSON-RPC frame exceeds 256 KiB",
        ));
    }
    if bytes.last() != Some(&b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Incomplete Signal JSON-RPC frame",
        ));
    }
    String::from_utf8(bytes).map(Some).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Signal JSON-RPC frame is not UTF-8",
        )
    })
}

pub(super) fn read_signal_message_until(
    reader: &mut impl BufRead,
    stop: Option<&AtomicBool>,
) -> io::Result<Option<IncomingMessage>> {
    loop {
        let Some(line) = read_frame_until(reader, stop)? else {
            return Ok(None);
        };

        let json: serde_json::Value = serde_json::from_str(&line)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;

        if !is_supported_notification(&json) {
            continue;
        }

        let message = parse_signal_notification(&line).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "Invalid Signal data message")
        })?;

        return Ok(Some(message));
    }
}

pub(super) fn write_signal_reply(
    writer: &mut impl Write,
    account: Option<&str>,
    reply: &OutgoingMessage,
    request_id: u64,
) -> io::Result<()> {
    write_signal_part(
        writer,
        account,
        &reply.destination,
        &reply.text,
        &reply.attachments,
        request_id,
    )
}

pub(super) fn write_signal_part(
    writer: &mut impl Write,
    account: Option<&str>,
    destination: &Destination,
    text: &str,
    attachments: &[String],
    request_id: u64,
) -> io::Result<()> {
    let mut params = serde_json::json!({});
    if !text.is_empty() || attachments.is_empty() {
        let (text, styles) = format_text(text);
        params["message"] = serde_json::json!(text);
        if !styles.is_empty() {
            params["textStyle"] = serde_json::json!(styles);
        }
    }
    if !attachments.is_empty() {
        params["attachments"] = serde_json::json!(attachments);
    }

    if let Some(account) = account {
        params["account"] = serde_json::json!(account);
    }

    match destination {
        Destination::Direct(recipient) => {
            params["recipient"] = serde_json::json!([recipient]);
        }
        Destination::Group(group_id) => {
            params["groupId"] = serde_json::json!(group_id);
        }
    }

    let request = serde_json::json!({
        "jsonrpc": "2.0",
        "id": request_id,
        "method": "send",
        "params": params,
    });

    writeln!(writer, "{request}")
}

pub(super) fn read_rpc_response(
    reader: &mut impl BufRead,
    expected_id: u64,
    pending: &mut VecDeque<IncomingMessage>,
) -> io::Result<serde_json::Value> {
    loop {
        let Some(line) = read_frame(reader)? else {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Socket closed before acknowledgment",
            ));
        };

        let response: serde_json::Value = serde_json::from_str(&line)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;

        // Preserve notifications arriving before acknowledgment.
        if response["method"] == "receive" {
            if is_supported_notification(&response) {
                let message = parse_signal_notification(&line).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "Invalid Signal data message")
                })?;

                if pending.len() >= 4096 {
                    return Err(io::Error::other("Signal pending message limit reached"));
                }
                pending.push_back(message);
            }

            continue;
        }

        if response["jsonrpc"] != "2.0" || response["id"].as_u64() != Some(expected_id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unexpected JSON-RPC response",
            ));
        }

        if response.get("result").is_some() == response.get("error").is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid JSON-RPC result",
            ));
        }
        return Ok(response);
    }
}

pub(super) fn validate_send_response(response: &serde_json::Value) -> io::Result<()> {
    if let Some(error) = response.get("error") {
        let code = error.get("code").and_then(|value| value.as_i64());
        return Err(io::Error::other(format!(
            "Send failed: Signal daemon rejected request (code {code:?})"
        )));
    }
    if let Some(results) = response["result"].get("results")
        && !results
            .as_array()
            .is_some_and(|rows| !rows.is_empty() && rows.iter().all(|row| row["type"] == "SUCCESS"))
    {
        return Err(io::Error::other(
            "Send failed: recipient result was not successful",
        ));
    }
    Ok(())
}
