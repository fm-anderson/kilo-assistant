//! Development-only mock Signal JSON-RPC daemon for exercising the socket client.
//! This is not the transport implementation used to send production messages.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::Path;

pub fn run_mock_daemon(path: &Path) -> io::Result<()> {
    let profile = crate::profile::Profile::load()?;
    let help = profile
        .route("/help", false)
        .expect("core help command must exist");
    let (help, _) = super::formatting::format_text(&help);
    let listener = UnixListener::bind(path)?;

    println!("Mock daemon listening at {}", path.display());

    let (socket, _) = listener.accept()?;
    let mut reader = BufReader::new(socket);

    let exchanges = [
        ("ping", Some("pong")),
        ("What does the DAF use to move people and equipment?", None),
        ("/help", Some(help.as_str())),
    ];

    // Send notifications before acknowledging replies.
    for (i, (text, _)) in exchanges.iter().enumerate() {
        let notification = serde_json::json!({
            "method": "receive",
            "params": {
                "envelope": {
                    "sourceNumber": "+15550000001",
                    "timestamp": 123456789 + i,
                    "dataMessage": {
                        "message": text
                    }
                }
            }
        });

        writeln!(reader.get_mut(), "{notification}")?;
    }

    println!("Mock daemon sent {} notifications", exchanges.len());

    let mut request_id = 1_u64;
    for (text, expected_message) in &exchanges {
        loop {
            let mut line = String::new();

            if reader.read_line(&mut line)? == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Bot disconnected before sending a reply",
                ));
            }

            let request: serde_json::Value = serde_json::from_str(&line)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;

            if request["jsonrpc"] == "2.0"
                && request["method"] == "getUserStatus"
                && request["id"].as_u64() == Some(request_id)
            {
                // This mock has no real Signal accounts to resolve.
                let response = serde_json::json!({"jsonrpc":"2.0", "id":request_id, "result":[]});
                writeln!(reader.get_mut(), "{response}")?;
                request_id += 1;
                continue;
            }

            if request["jsonrpc"] == "2.0"
                && matches!(
                    request["method"].as_str(),
                    Some("sendTyping" | "sendReaction")
                )
                && request["id"].as_u64() == Some(request_id)
            {
                let response = serde_json::json!({"jsonrpc":"2.0", "id":request_id, "result":{}});
                writeln!(reader.get_mut(), "{response}")?;
                request_id += 1;
                continue;
            }

            if request["jsonrpc"] != "2.0"
                || request["method"] != "send"
                || request["id"].as_u64() != Some(request_id)
                || request["params"]["recipient"] != serde_json::json!(["+15550000001"])
                || request["params"].get("groupId").is_some()
                || request["params"].get("account").is_some_and(|value| {
                    value
                        .as_str()
                        .is_none_or(|account| account.trim().is_empty())
                })
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Unexpected JSON-RPC request or destination",
                ));
            }

            let reply = request["params"]["message"]
                .as_str()
                .filter(|text| !text.trim().is_empty())
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "Missing or empty reply")
                })?;

            if let Some(expected) = expected_message
                && reply != *expected
                && !(*text == "/help"
                    && reply
                        .strip_prefix(*expected)
                        .is_some_and(|suffix| suffix.starts_with("\n\nAuthorization\n")))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Unexpected command reply",
                ));
            }

            println!("\nMock daemon received reply {request_id}:\n{reply}");

            let acknowledgment = serde_json::json!({
                "jsonrpc": "2.0",
                "id": request_id,
                "result": {}
            });

            writeln!(reader.get_mut(), "{acknowledgment}")?;
            request_id += 1;
            break;
        }
    }

    println!("\nMock daemon completed all three exchanges");
    std::fs::remove_file(path)?;
    Ok(())
}
