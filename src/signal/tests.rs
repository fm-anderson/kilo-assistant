use super::GroupActivation;
use super::protocol::{
    parse_signal_notification, read_rpc_response, read_signal_message_until,
    validate_send_response, write_signal_reply,
};
use super::socket::{Session, run_connection_until};
use crate::bot::{Destination, IncomingMessage, OutgoingMessage, handle_message};
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;

fn read_signal_message(reader: &mut impl BufRead) -> io::Result<Option<IncomingMessage>> {
    read_signal_message_until(reader, None)
}

fn read_send_ack(
    reader: &mut impl BufRead,
    expected_id: u64,
    pending: &mut VecDeque<IncomingMessage>,
) -> io::Result<()> {
    validate_send_response(&read_rpc_response(reader, expected_id, pending)?)
}

fn run_connection(
    socket: UnixStream,
    account: Option<&str>,
    activation: &GroupActivation,
    handle: &mut impl FnMut(&IncomingMessage, &mut Session, bool) -> io::Result<OutgoingMessage>,
) -> io::Result<()> {
    run_connection_until(socket, account, activation, handle, None)
}

const EXPECTED_DIRECT_HELP: &str = "**KILO Assistant** — general document support\n\n**Ask a Question**\nAsk a document question in plain English.\n\n**General**\n• **/help** — Command list\n• **/status** — System status\n• **/manuals** — Indexed publications\n• **/about** — About this assistant";
const EXPECTED_GROUP_HELP: &str = "**KILO Assistant** — general document support\n\n**Ask a Question**\nAsk a document question using the same group activation as this command.\n\n**General**\n• **/help** — Command list\n• **/status** — System status\n• **/manuals** — Indexed publications\n• **/about** — About this assistant";

#[test]
fn group_messages_reply_to_group() {
    let notification = serde_json::json!({
        "method": "receive",
        "params": {
            "envelope": {
                "sourceNumber": "+15550000001",
                "dataMessage": {
                    "message": "!kilo ping",
                    "groupInfo": {
                        "groupId": "group-abc"
                    }
                }
            }
        }
    });

    let mut incoming = parse_signal_notification(&notification.to_string())
        .expect("Expected a valid group message");
    assert!(
        super::GroupActivation::new("kilo", None)
            .unwrap()
            .prepare(&mut incoming)
    );

    assert_eq!(incoming.group_id.as_deref(), Some("group-abc"));

    let reply = handle_message(&incoming);

    assert_eq!(reply.text, "pong");
    assert_eq!(
        reply.destination,
        Destination::Group("group-abc".to_string())
    );

    let mut buffer = Vec::new();
    write_signal_reply(&mut buffer, Some("+15550000099"), &reply, 42).unwrap();

    let request: serde_json::Value = serde_json::from_slice(&buffer).unwrap();

    assert_eq!(request["params"]["groupId"], "group-abc");
    assert!(request["params"].get("recipient").is_none());
}

#[test]
fn parses_signal_notifications() {
    let direct_json = r#"{
        "method": "receive",
        "params": {
            "envelope": {
                "sourceNumber": "+15550000001",
                "dataMessage": {
                    "message": "ping"
                }
            }
        }
    }"#;

    let incoming = parse_signal_notification(direct_json).expect("Expected a valid Signal message");

    assert_eq!(incoming.sender, "+15550000001");
    assert_eq!(incoming.text, "ping");
    assert_eq!(incoming.group_id, None);

    let reply = handle_message(&incoming);
    assert_eq!(reply.text, "pong");
    assert_eq!(
        reply.destination,
        Destination::Direct("+15550000001".to_string())
    );

    let uuid_json = r#"{
        "method": "receive",
        "params": {
            "envelope": {
                "sourceUuid": "sender-uuid-123",
                "dataMessage": {
                    "message": "ping"
                }
            }
        }
    }"#;

    let incoming =
        parse_signal_notification(uuid_json).expect("Expected a message with a UUID sender");

    assert_eq!(incoming.sender, "sender-uuid-123");
    assert_eq!(incoming.text, "ping");

    assert!(parse_signal_notification("invalid json").is_none());
    assert!(parse_signal_notification(r#"{"method":"version"}"#).is_none());
}

#[test]
fn socket_reads_separate_json_messages() {
    let (mut daemon, bot) = UnixStream::pair().unwrap();

    let receipt = serde_json::json!({
        "method": "receive",
        "params": {
            "envelope": {
                "sourceNumber": "+15550000001",
                "receiptMessage": {
                    "isDelivery": true
                }
            }
        }
    });

    writeln!(daemon, "{receipt}").unwrap();

    for text in ["ping", "/help"] {
        let notification = serde_json::json!({
            "method": "receive",
            "params": {
                "envelope": {
                    "sourceNumber": "+15550000001",
                    "dataMessage": {
                        "message": text
                    }
                }
            }
        });

        writeln!(daemon, "{notification}").unwrap();
    }

    drop(daemon);

    let mut reader = BufReader::new(bot);

    let first = read_signal_message(&mut reader).unwrap().unwrap();
    let second = read_signal_message(&mut reader).unwrap().unwrap();

    assert_eq!(first.text, "ping");
    assert_eq!(second.text, "/help");

    assert_eq!(handle_message(&first).text, "pong");
    assert_eq!(handle_message(&second).text, EXPECTED_DIRECT_HELP);

    assert!(read_signal_message(&mut reader).unwrap().is_none());
}

#[test]
fn sends_signal_reply_over_socket() {
    let (mut bot, daemon) = UnixStream::pair().unwrap();

    let reply = OutgoingMessage {
        destination: Destination::Direct("+15550000001".to_string()),
        text: "pong".to_string(),
        attachments: Vec::new(),
        followups: Vec::new(),
    };

    write_signal_reply(&mut bot, Some("+15550000099"), &reply, 42).unwrap();

    let mut reader = BufReader::new(daemon);
    let mut line = String::new();

    reader.read_line(&mut line).unwrap();

    let request: serde_json::Value = serde_json::from_str(&line).unwrap();

    assert_eq!(request["jsonrpc"], "2.0");
    assert_eq!(request["id"].as_u64(), Some(42));
    assert_eq!(request["method"], "send");
    assert_eq!(request["params"]["account"], "+15550000099");
    assert_eq!(request["params"]["message"], "pong");
    assert_eq!(
        request["params"]["recipient"],
        serde_json::json!(["+15550000001"])
    );
    assert!(request["params"].get("groupId").is_none());

    let mut buffer = Vec::new();
    write_signal_reply(&mut buffer, None, &reply, 7).unwrap();
    let request: serde_json::Value = serde_json::from_slice(&buffer).unwrap();
    assert!(request["params"].get("account").is_none());
    assert_eq!(
        request["params"]["recipient"],
        serde_json::json!(["+15550000001"])
    );
    assert_eq!(request["params"]["message"], "pong");
    assert!(request["params"].get("textStyle").is_none());
}

#[test]
fn validates_send_acknowledgments() {
    let success = r#"{"jsonrpc":"2.0","id":1,"result":{}}"#;
    let mut pending = VecDeque::new();

    let mut reader = io::Cursor::new(format!("{success}\n"));
    assert!(read_send_ack(&mut reader, 1, &mut pending).is_ok());

    let failure = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"Send failed"}}"#;
    let mut reader = io::Cursor::new(format!("{failure}\n"));

    let error = read_send_ack(&mut reader, 1, &mut pending).unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert!(error.to_string().contains("Send failed"));

    let failed_recipient =
        r#"{"jsonrpc":"2.0","id":1,"result":{"results":[{"type":"IDENTITY_FAILURE"}]}}"#;
    let mut reader = io::Cursor::new(format!("{failed_recipient}\n"));
    assert!(read_send_ack(&mut reader, 1, &mut pending).is_err());

    let notification = serde_json::json!({
        "method": "receive",
        "params": {
            "envelope": {
                "sourceNumber": "+15550000002",
                "dataMessage": {
                    "message": "/help"
                }
            }
        }
    });

    let input = format!("{notification}\n{success}\n");
    let mut reader = io::Cursor::new(input);

    read_send_ack(&mut reader, 1, &mut pending).unwrap();

    let message = pending.pop_front().expect("Expected queued message");

    assert_eq!(message.sender, "+15550000002");
    assert_eq!(message.text, "/help");
    assert!(pending.is_empty());
}

#[test]
fn reconnect_backoff_is_bounded() {
    use super::socket::next_reconnect_delay;
    use std::time::Duration;

    let mut delay = Duration::from_secs(1);
    for expected in [2, 4, 8, 16, 30, 30] {
        delay = next_reconnect_delay(delay);
        assert_eq!(delay, Duration::from_secs(expected));
    }
}

#[test]
fn reconnect_retries_unavailable_socket_but_not_invalid_configuration() {
    use super::socket::retryable_connect_error;

    for kind in [io::ErrorKind::NotFound, io::ErrorKind::ConnectionRefused] {
        assert!(retryable_connect_error(&io::Error::from(kind)));
    }
    for kind in [io::ErrorKind::PermissionDenied, io::ErrorKind::InvalidInput] {
        assert!(!retryable_connect_error(&io::Error::from(kind)));
    }
}

#[test]
fn fresh_session_resumes_after_unacknowledged_send_without_replaying_reply() {
    use std::time::Duration;

    let activation = super::GroupActivation::new("kilo", None).unwrap();
    let mut handled = Vec::new();
    let mut handler =
        |message: &crate::bot::IncomingMessage, _: &mut super::socket::Session, _: bool| {
            handled.push(message.text.clone());
            Ok(handle_message(message))
        };

    for (question, expected_reply, acknowledge) in [
        ("ping", "pong", false),
        ("/help", EXPECTED_DIRECT_HELP, true),
    ] {
        let (bot, daemon) = UnixStream::pair().unwrap();
        let timeout = Some(Duration::from_secs(2));
        bot.set_read_timeout(timeout).unwrap();
        daemon.set_read_timeout(timeout).unwrap();
        let daemon_thread = std::thread::spawn(move || {
            let mut reader = BufReader::new(daemon);
            let notification = serde_json::json!({
                "method": "receive",
                "params": { "envelope": {
                    "sourceNumber": "+15550000001",
                    "dataMessage": { "message": question }
                }}
            });
            writeln!(reader.get_mut(), "{notification}").unwrap();
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let request: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["id"], 1);
            assert_eq!(
                request["params"]["message"],
                super::formatting::format_text(expected_reply).0
            );
            if acknowledge {
                writeln!(
                    reader.get_mut(),
                    r#"{{"jsonrpc":"2.0","id":1,"result":{{}}}}"#
                )
                .unwrap();
            }
        });
        let result = run_connection(bot, None, &activation, &mut handler);
        daemon_thread.join().unwrap();
        if acknowledge {
            assert!(result.is_ok());
        } else {
            let error = result.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
            assert!(error.to_string().contains("reply will not be retried"));
        }
    }
    assert_eq!(handled, ["ping", "/help"]);
}

const BOT_NUMBER: &str = "+15550000099";

fn group_notification(text: &str, mentions: serde_json::Value) -> String {
    serde_json::json!({
        "method": "receive",
        "params": { "envelope": {
            "sourceNumber": "+15550000001",
            "dataMessage": {
                "message": text,
                "groupInfo": { "groupId": "group-abc" },
                "mentions": mentions
            }
        }}
    })
    .to_string()
}

fn group_activation() -> super::GroupActivation {
    super::GroupActivation::new("kilo", Some(BOT_NUMBER.to_string())).unwrap()
}

#[test]
fn group_prefix_must_be_an_exact_leading_command() {
    let activation = group_activation();
    for (text, expected) in [
        ("!kilo ping", Some("ping")),
        ("  !KILO\t/help  ", Some("/help")),
        ("!kilo", Some("")),
        ("ping", None),
        ("/help", None),
        ("@kilo ping", None),
        ("!kilokilo ping", None),
        ("hello !kilo ping", None),
        ("!other ping", None),
    ] {
        let mut incoming =
            parse_signal_notification(&group_notification(text, serde_json::json!([]))).unwrap();
        assert_eq!(
            activation.prepare(&mut incoming),
            expected.is_some(),
            "{text}"
        );
        if let Some(expected) = expected {
            assert_eq!(incoming.text, expected);
        }
    }
    let renamed = super::GroupActivation::new("dispatch", None).unwrap();
    let mut incoming =
        parse_signal_notification(&group_notification("!dispatch ping", serde_json::json!([])))
            .unwrap();
    assert!(renamed.prepare(&mut incoming));
    assert_eq!(incoming.text, "ping");
}

#[test]
fn native_mentions_match_bot_identity_and_strip_utf16_spans() {
    let activation = group_activation();
    for (text, mentions, expected) in [
        (
            "\u{fffc} ping",
            serde_json::json!([{"number": BOT_NUMBER, "uuid": "ignored", "start": 0, "length": 1}]),
            "ping",
        ),
        (
            "ping \u{fffc}",
            serde_json::json!([{"number": BOT_NUMBER, "uuid": null, "start": 5, "length": 1}]),
            "ping",
        ),
        (
            "\u{1f680} \u{fffc} question?",
            serde_json::json!([{"number": BOT_NUMBER, "start": 3, "length": 1}]),
            "\u{1f680}   question?",
        ),
        (
            "\u{fffc} !Kilo ping",
            serde_json::json!([{"number": BOT_NUMBER, "start": 0, "length": 1}]),
            "ping",
        ),
        (
            "\u{fffc} ping \u{fffc}",
            serde_json::json!([{"number": BOT_NUMBER, "start": 0, "length": 1}, {"number": BOT_NUMBER, "start": 7, "length": 1}]),
            "ping",
        ),
    ] {
        let mut incoming = parse_signal_notification(&group_notification(text, mentions)).unwrap();
        assert!(activation.prepare(&mut incoming));
        assert_eq!(incoming.text, expected);
    }
    let no_account = super::GroupActivation::new("kilo", None).unwrap();
    let mut incoming = parse_signal_notification(&group_notification(
        "\u{fffc} ping",
        serde_json::json!([{"number": BOT_NUMBER, "start": 0, "length": 1}]),
    ))
    .unwrap();
    assert!(!no_account.prepare(&mut incoming));
}

#[test]
fn other_mentions_and_malformed_spans_do_not_activate() {
    let activation = group_activation();
    for mentions in [
        serde_json::json!([]),
        serde_json::json!([{"uuid": "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee", "start": 0, "length": 1}]),
        serde_json::json!([{"number": "+15550000002", "uuid": "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee", "start": 0, "length": 1}]),
        serde_json::json!([{"number": BOT_NUMBER, "start": 100, "length": 1}]),
        serde_json::json!([{"number": BOT_NUMBER, "start": 0, "length": 0}]),
        serde_json::json!([{"number": BOT_NUMBER, "start": -1, "length": 1}]),
    ] {
        let mut incoming =
            parse_signal_notification(&group_notification("\u{fffc} ping", mentions)).unwrap();
        assert!(!activation.prepare(&mut incoming));
    }
    let mut incoming = parse_signal_notification(&group_notification(
        "\u{1f680} ping",
        serde_json::json!([{"number": BOT_NUMBER, "start": 1, "length": 1}]),
    ))
    .unwrap();
    assert!(!activation.prepare(&mut incoming));
}

#[test]
fn direct_messages_do_not_require_or_strip_group_activation() {
    let activation = group_activation();
    for text in ["ping", "/help", "What is SF 91?", "!kilo ping"] {
        let raw = serde_json::json!({"method": "receive", "params": {"envelope": {
            "sourceNumber": "+15550000001", "dataMessage": {"message": text}
        }}})
        .to_string();
        let mut incoming = parse_signal_notification(&raw).unwrap();
        assert!(activation.prepare(&mut incoming));
        assert_eq!(incoming.text, text);
    }
}

#[test]
fn activation_config_rejects_invalid_name() {
    for name in ["", "!kilo", "two words", "bot.bot"] {
        assert!(super::GroupActivation::new(name, None).is_err());
    }
    assert!(super::GroupActivation::new("Bot_2-test", Some(BOT_NUMBER.to_string())).is_ok());
}

#[test]
fn socket_ignores_unaddressed_group_traffic_including_queued_notifications() {
    use std::time::Duration;

    let (bot, daemon) = UnixStream::pair().unwrap();
    let timeout = Some(Duration::from_secs(2));
    bot.set_read_timeout(timeout).unwrap();
    daemon.set_read_timeout(timeout).unwrap();
    let daemon_thread = std::thread::spawn(move || {
        let mut reader = BufReader::new(daemon);
        for text in ["ping", "!kilo ping"] {
            writeln!(
                reader.get_mut(),
                "{}",
                group_notification(text, serde_json::json!([]))
            )
            .unwrap();
        }
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let request: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["id"], 1);
        assert_eq!(request["params"]["message"], "pong");
        assert_eq!(request["params"]["groupId"], "group-abc");

        // A reaction has no text. Ordinary chatter and a mention of another
        // account must not trigger a send, including while waiting for the ack.
        let reaction = serde_json::json!({"method": "receive", "params": {"envelope": {
            "sourceNumber": "+15550000001", "dataMessage": {"message": null, "reaction": {"emoji": "x"}}
        }}});
        writeln!(reader.get_mut(), "{reaction}").unwrap();
        writeln!(
            reader.get_mut(),
            "{}",
            group_notification("/help", serde_json::json!([]))
        )
        .unwrap();
        writeln!(
            reader.get_mut(),
            "{}",
            group_notification(
                "\u{fffc} ping",
                serde_json::json!([{"number": "+15550000002", "start": 0, "length": 1}])
            )
        )
        .unwrap();
        writeln!(
            reader.get_mut(),
            "{}",
            group_notification(
                "\u{fffc} /help",
                serde_json::json!([{"number": BOT_NUMBER, "start": 0, "length": 1}])
            )
        )
        .unwrap();
        writeln!(
            reader.get_mut(),
            r#"{{"jsonrpc":"2.0","id":1,"result":{{}}}}"#
        )
        .unwrap();

        line.clear();
        reader.read_line(&mut line).unwrap();
        let request: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["id"], 2);
        assert_eq!(
            request["params"]["message"],
            super::formatting::format_text(EXPECTED_GROUP_HELP).0
        );
        writeln!(
            reader.get_mut(),
            r#"{{"jsonrpc":"2.0","id":2,"result":{{}}}}"#
        )
        .unwrap();
    });
    let mut handled = Vec::new();
    let result = run_connection(bot, None, &group_activation(), &mut |incoming, _, _| {
        handled.push(incoming.text.clone());
        Ok(handle_message(incoming))
    });
    daemon_thread.join().unwrap();
    result.unwrap();
    assert_eq!(handled, ["ping", "/help"]);
}

#[test]
fn whoami_preserves_both_sender_fields_and_handles_missing_values() {
    for (uuid, phone) in [
        (
            Some("12345678-1234-1234-1234-123456789abc"),
            Some("+15550000001"),
        ),
        (Some("12345678-1234-1234-1234-123456789abc"), None),
        (None, Some("+15550000001")),
    ] {
        let notification = serde_json::json!({
            "method": "receive",
            "params": {"envelope": {
                "sourceUuid": uuid,
                "sourceNumber": phone,
                "dataMessage": {"message": "/whoami"}
            }}
        });
        let incoming = parse_signal_notification(&notification.to_string()).unwrap();
        assert_eq!(incoming.sender_uuid.as_deref(), uuid);
        assert_eq!(incoming.sender_phone.as_deref(), phone);
        let reply = crate::bot::handle_message_with_answer(&incoming, |_| {
            panic!("Identity command must not invoke answering");
        });
        assert_eq!(
            reply.text,
            format!(
                "Your Signal Identity\n\n• ID: {}\n• Phone: {}",
                uuid.unwrap_or("Not available"),
                phone.unwrap_or("Not available")
            )
        );
        assert_eq!(
            reply.destination,
            Destination::Direct(phone.or(uuid).unwrap().to_string())
        );
    }
}

#[test]
fn lookup_requires_registered_matching_phone_and_valid_uuid() {
    use super::socket::resolved_uuid;
    let phone = "+15550000001";
    let uuid = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let result = serde_json::json!([{"recipient": phone, "number": phone, "uuid": uuid, "isRegistered": true}]);
    assert_eq!(resolved_uuid(&result, phone).as_deref(), Some(uuid));
    for (field, value) in [
        ("number", serde_json::json!("+15550000002")),
        ("recipient", serde_json::json!("+15550000002")),
        ("isRegistered", serde_json::json!(false)),
        ("uuid", serde_json::json!("invalid")),
        (
            "uuid",
            serde_json::json!("00000000-0000-0000-0000-000000000000"),
        ),
    ] {
        let mut bad = result.clone();
        bad[0][field] = value;
        assert!(resolved_uuid(&bad, phone).is_none());
    }
    assert!(resolved_uuid(&serde_json::json!([]), phone).is_none());
    assert!(
        resolved_uuid(
            &serde_json::json!([result[0].clone(), result[0].clone()]),
            phone
        )
        .is_none()
    );
}

#[test]
fn lookup_and_welcome_share_reader_and_preserve_queued_messages() {
    use crate::security::AuthorizationTransport;
    use std::time::Duration;
    let phone = "+15550000001";
    let uuid = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let (bot, daemon) = UnixStream::pair().unwrap();
    daemon
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let thread = std::thread::spawn(move || {
        let mut reader = BufReader::new(daemon);
        let notify = |text: &str| serde_json::json!({"method":"receive", "params":{"envelope":{"sourceNumber":phone,"dataMessage":{"message":text}}}});
        writeln!(reader.get_mut(), "{}", notify("ping")).unwrap();
        for id in 1..=4 {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let request: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["id"], id);
            assert_eq!(request["params"]["account"], "+15550000099");
            let response = match id {
                1 => {
                    assert_eq!(request["method"], "getUserStatus");
                    assert_eq!(request["params"]["recipient"], serde_json::json!([phone]));
                    writeln!(reader.get_mut(), "{}", notify("/help")).unwrap();
                    serde_json::json!({"jsonrpc":"2.0","id":id,"result":[{"recipient":phone,"number":phone,"uuid":uuid,"isRegistered":true}]})
                }
                2 => {
                    assert_eq!(request["method"], "send");
                    assert_eq!(request["params"]["recipient"], serde_json::json!([uuid]));
                    assert_eq!(request["params"]["message"], "Welcome");
                    serde_json::json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Rejected"}})
                }
                _ => {
                    assert_eq!(request["method"], "send");
                    assert_eq!(request["params"]["recipient"], serde_json::json!([phone]));
                    assert_eq!(
                        request["params"]["message"],
                        if id == 3 {
                            "pong".to_string()
                        } else {
                            super::formatting::format_text(EXPECTED_DIRECT_HELP).0
                        }
                    );
                    serde_json::json!({"jsonrpc":"2.0","id":id,"result":{}})
                }
            };
            writeln!(reader.get_mut(), "{response}").unwrap();
        }
    });
    let mut handled = Vec::new();
    let result = run_connection(
        bot,
        Some("+15550000099"),
        &group_activation(),
        &mut |incoming, session, first| {
            handled.push(incoming.text.clone());
            if first {
                assert_eq!(session.resolve_phone(phone)?.as_deref(), Some(uuid));
                assert!(session.welcome(uuid, "Welcome").is_err());
            }
            Ok(handle_message(incoming))
        },
    );
    thread.join().unwrap();
    result.unwrap();
    assert_eq!(handled, ["ping", "/help"]);
}

#[test]
fn feedback_targets_original_message_in_direct_and_group_conversations() {
    use super::feedback::reaction_params;
    use serde_json::json;
    let uuid = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    for group in [None, Some("group-abc")] {
        let mut data = json!({"message":"What is SF 91?","timestamp":12345});
        if let Some(group) = group {
            data["groupInfo"] = json!({"groupId":group});
        }
        let notification = json!({"method":"receive","params":{"envelope":{
            "sourceUuid":uuid,"timestamp":54321,"dataMessage":data
        }}});
        let mut incoming = parse_signal_notification(&notification.to_string()).unwrap();
        assert_eq!(incoming.timestamp, Some(12345));
        let params = reaction_params(&incoming, "\u{1f50d}", false).unwrap();
        assert_eq!(params["targetAuthor"], uuid);
        assert_eq!(params["targetTimestamp"], 12345);
        assert_eq!(params["emoji"], "\u{1f50d}");
        assert_eq!(params["remove"], false);
        if let Some(group) = group {
            assert_eq!(params["groupId"], group);
            assert!(params.get("recipient").is_none());
        } else {
            assert_eq!(params["recipient"], json!([uuid]));
            assert!(params.get("groupId").is_none());
        }
        incoming.timestamp = None;
        assert!(reaction_params(&incoming, "\u{1f50d}", false).is_none());
    }
}

// The fake daemon rejects optional feedback when requested, but always accepts
// the ordinary answer. Incoming notifications can arrive during any RPC.
fn exercise_feedback(success: bool, reject_feedback: bool, group: bool) {
    use serde_json::{Value, json};
    use std::time::Duration;
    let uuid = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let (bot, daemon) = UnixStream::pair().unwrap();
    daemon
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let server = std::thread::spawn(move || {
        let mut reader = BufReader::new(daemon);
        let notify = |text: &str, timestamp: u64, group: bool| {
            let mut data = json!({"message":text,"timestamp":timestamp});
            if group {
                data["groupInfo"] = json!({"groupId":"group-abc"});
            }
            json!({"method":"receive","params":{"envelope":{
                "sourceUuid":uuid,"dataMessage":data
            }}})
        };
        let question = if group {
            "!kilo What is SF 91?"
        } else {
            "What is SF 91?"
        };
        writeln!(reader.get_mut(), "{}", notify(question, 12345, group)).unwrap();
        let mut methods = vec!["sendReaction", "sendTyping"];
        if !reject_feedback {
            methods.push("sendTyping"); // stop
        }
        methods.push("send");
        if !reject_feedback {
            methods.push("sendReaction"); // remove searching
        }
        methods.push("send"); // queued ping, no feedback
        let mut typing_started = false;
        let mut answer_sent = false;
        let mut reaction_started = false;
        let total = methods.len();
        for (i, method) in methods.into_iter().enumerate() {
            let id = i + 1;
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            let request: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["id"], id);
            assert_eq!(request["method"], method);
            assert_eq!(request["params"]["account"], "+15550000099");
            let params = &request["params"];
            if group && id != total {
                assert_eq!(params["groupId"], "group-abc");
                assert!(params.get("recipient").is_none());
            } else {
                assert_eq!(params["recipient"], json!([uuid]));
            }
            match method {
                "sendReaction" => {
                    assert_eq!(params["targetAuthor"], uuid);
                    assert_eq!(params["targetTimestamp"], 12345);
                    if !reaction_started {
                        assert_eq!(params["emoji"], "\u{1f50d}");
                        assert_eq!(params["remove"], false);
                        reaction_started = true;
                        writeln!(reader.get_mut(), "{}", notify("ping", 12346, false)).unwrap();
                    } else {
                        assert!(answer_sent);
                        assert_eq!(params["emoji"], "\u{1f50d}");
                        assert_eq!(params["remove"], true);
                    }
                }
                "sendTyping" => {
                    assert_eq!(params["stop"], typing_started);
                    typing_started = true;
                }
                "send" => {
                    let expected = if answer_sent {
                        "pong"
                    } else if success {
                        "Answer"
                    } else {
                        "Technical fallback"
                    };
                    assert_eq!(params["message"], expected);
                    answer_sent = true;
                }
                _ => unreachable!(),
            }
            let response = if reject_feedback && method != "send" {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Rejected"}})
            } else {
                json!({"jsonrpc":"2.0","id":id,"result":{}})
            };
            writeln!(reader.get_mut(), "{response}").unwrap();
        }
    });
    let mut handled = Vec::new();
    let result = run_connection(
        bot,
        Some("+15550000099"),
        &group_activation(),
        &mut |incoming, session, _| {
            handled.push(incoming.text.clone());
            let reply = if incoming.text == "ping" {
                handle_message(incoming)
            } else {
                let text = session.with_feedback(incoming, || {
                    if success {
                        "Answer"
                    } else {
                        "Technical fallback"
                    }
                });
                OutgoingMessage {
                    destination: incoming.group_id.as_ref().map_or_else(
                        || Destination::Direct(incoming.sender.clone()),
                        |id| Destination::Group(id.clone()),
                    ),
                    text: text.into(),
                    attachments: Vec::new(),
                    followups: Vec::new(),
                }
            };
            Ok(reply)
        },
    );
    server.join().unwrap();
    result.unwrap();
    assert_eq!(handled, ["What is SF 91?", "ping"]);
}

#[test]
fn feedback_removes_search_reaction_after_ack_and_preserves_queued_messages() {
    exercise_feedback(true, false, false);
    exercise_feedback(true, false, true);
}

#[test]
fn feedback_removes_search_reaction_after_technical_failure() {
    exercise_feedback(false, false, false);
}

#[test]
fn rejected_feedback_does_not_prevent_reply() {
    exercise_feedback(true, true, false);
}

#[test]
fn typing_refreshes_during_answering_and_stops_before_reply() {
    use serde_json::{Value, json};
    use std::{sync::mpsc, time::Duration};
    let phone = "+15550000001";
    let (bot, daemon) = UnixStream::pair().unwrap();
    daemon
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let (refreshed, wait_for_refresh) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let mut reader = BufReader::new(daemon);
        // No timestamp: typing still works, but no reaction may be sent.
        let notification = json!({"method":"receive","params":{"envelope":{
            "sourceNumber":phone,"dataMessage":{"message":"What is SF 91?"}
        }}});
        writeln!(reader.get_mut(), "{notification}").unwrap();
        let mut started = 0;
        let mut stopped = false;
        let mut refreshed = Some(refreshed);
        for id in 1_u64.. {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            let request: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["id"], id);
            assert_eq!(request["params"]["recipient"], json!([phone]));
            let method = request["method"].as_str().unwrap();
            match method {
                "sendTyping" => {
                    assert!(!stopped);
                    if request["params"]["stop"] == true {
                        assert!(started >= 2);
                        stopped = true;
                    } else {
                        started += 1;
                    }
                }
                "send" => {
                    assert!(stopped);
                    assert_eq!(request["params"]["message"], "Answer");
                }
                _ => panic!("Unexpected feedback method"),
            }
            writeln!(
                reader.get_mut(),
                "{}",
                json!({"jsonrpc":"2.0","id":id,"result":{}})
            )
            .unwrap();
            if started >= 2
                && let Some(ready) = refreshed.take()
            {
                ready.send(()).unwrap();
            }
            if method == "send" {
                break;
            }
        }
    });
    let result = run_connection(
        bot,
        None,
        &group_activation(),
        &mut |incoming, session, _| {
            let text = session.with_feedback_interval(incoming, Duration::from_millis(10), || {
                wait_for_refresh
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
                "Answer"
            });
            Ok(OutgoingMessage {
                destination: Destination::Direct(incoming.sender.clone()),
                text: text.into(),
                attachments: Vec::new(),
                followups: Vec::new(),
            })
        },
    );
    server.join().unwrap();
    result.unwrap();
}

#[test]
fn attachment_only_notifications_are_preserved_and_group_activation_applies() {
    use serde_json::json;
    let notification = |text: serde_json::Value, group: bool| {
        let mut data =
            json!({"message":text,"attachments":[{"id":"sample","contentType":"image/png"}]});
        if group {
            data["groupInfo"] = json!({"groupId":"group-abc"});
        }
        json!({"method":"receive","params":{"envelope":{"sourceNumber":"+15550000001","dataMessage":data}}})
    };
    let direct = notification(serde_json::Value::Null, false);
    let mut missing_text = direct.clone();
    missing_text["params"]["envelope"]["dataMessage"]
        .as_object_mut()
        .unwrap()
        .remove("message");
    for value in [direct, missing_text, notification(json!("ping"), false)] {
        let mut reader = io::Cursor::new(format!("{value}\n"));
        let incoming = read_signal_message(&mut reader).unwrap().unwrap();
        assert!(incoming.has_attachments);
        assert_eq!(
            handle_message(&incoming).text,
            crate::bot::ATTACHMENT_UNSUPPORTED
        );
        let mut reader = io::Cursor::new(format!(
            "{value}\n{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{}}}}\n"
        ));
        let mut pending = VecDeque::new();
        read_send_ack(&mut reader, 1, &mut pending).unwrap();
        assert!(pending.pop_front().unwrap().has_attachments);
    }
    for (text, addressed) in [
        (serde_json::Value::Null, false),
        (json!("ping"), false),
        (json!("!kilo ping"), true),
    ] {
        let mut incoming =
            parse_signal_notification(&notification(text, true).to_string()).unwrap();
        assert_eq!(group_activation().prepare(&mut incoming), addressed);
        if addressed {
            let reply = handle_message(&incoming);
            assert_eq!(reply.destination, Destination::Group("group-abc".into()));
            assert_eq!(reply.text, crate::bot::ATTACHMENT_UNSUPPORTED);
        }
    }
}

fn exercise_multipart(reject_second: bool, group: bool) {
    use crate::bot::ReplyPart;
    use serde_json::json;
    use std::time::Duration;
    let (bot, daemon) = UnixStream::pair().unwrap();
    daemon
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    bot.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let server = std::thread::spawn(move || {
        let mut reader = BufReader::new(daemon);
        let mut data = json!({"message":"demo"});
        if group {
            data["message"] = json!("!kilo demo");
            data["groupInfo"] = json!({"groupId":"group-abc"});
        }
        let notification = json!({"method":"receive","params":{"envelope":{"sourceNumber":"+15550000001","dataMessage":data}}});
        writeln!(reader.get_mut(), "{notification}").unwrap();
        let methods = if reject_second {
            vec!["start", "send", "send", "stop"]
        } else {
            vec!["start", "send", "send", "send", "stop", "send"]
        };
        let mut sent = 0;
        for (index, method) in methods.into_iter().enumerate() {
            let id = index + 1;
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            let request: serde_json::Value = serde_json::from_str(&line).unwrap();
            assert_eq!(request["id"], id);
            if group && (sent < 3 || method == "stop") {
                assert_eq!(request["params"]["groupId"], "group-abc");
                assert!(request["params"].get("recipient").is_none());
            } else {
                assert_eq!(request["params"]["recipient"], json!(["+15550000001"]));
            }
            if method != "send" {
                assert_eq!(request["method"], "sendTyping");
                assert_eq!(request["params"]["stop"], method == "stop");
                writeln!(
                    reader.get_mut(),
                    "{}",
                    json!({"jsonrpc":"2.0","id":id,"result":{}})
                )
                .unwrap();
                continue;
            }
            assert_eq!(request["method"], "send");
            sent += 1;
            match sent {
                1 => {
                    assert_eq!(request["params"]["message"], "First");
                    assert_eq!(request["params"]["textStyle"], json!(["0:5:BOLD"]));
                    assert!(request["params"].get("attachments").is_none());
                    // Arrives while the first send is awaiting acknowledgment.
                    let ping = json!({"method":"receive","params":{"envelope":{"sourceNumber":"+15550000001","dataMessage":{"message":"ping"}}}});
                    writeln!(reader.get_mut(), "{ping}").unwrap();
                }
                2 => {
                    assert_eq!(request["params"]["message"], "🚚 Caption");
                    assert_eq!(request["params"]["textStyle"], json!(["3:7:ITALIC"]));
                    assert_eq!(
                        request["params"]["attachments"],
                        json!(["/example/sample.txt"])
                    );
                }
                3 => {
                    assert!(request["params"].get("message").is_none());
                    assert!(request["params"].get("textStyle").is_none());
                    assert_eq!(
                        request["params"]["attachments"],
                        json!(["/example/sample.png"])
                    );
                }
                4 => assert_eq!(request["params"]["message"], "pong"),
                _ => unreachable!(),
            }
            let response = if reject_second && sent == 2 {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Rejected"}})
            } else {
                json!({"jsonrpc":"2.0","id":id,"result":{}})
            };
            writeln!(reader.get_mut(), "{response}").unwrap();
        }
        if reject_second {
            // The client must not send the remaining part or replay the first.
            let mut line = String::new();
            assert_eq!(reader.read_line(&mut line).unwrap(), 0);
        }
    });
    let mut handled = Vec::new();
    let result = run_connection(bot, None, &group_activation(), &mut |incoming, _, _| {
        handled.push(incoming.text.clone());
        if incoming.text == "ping" {
            return Ok(handle_message(incoming));
        }
        Ok(OutgoingMessage::from_parts(
            incoming,
            vec![
                ReplyPart {
                    text: "**First**".into(),
                    attachments: Vec::new(),
                },
                ReplyPart {
                    text: "🚚 *Caption*".into(),
                    attachments: vec!["/example/sample.txt".into()],
                },
                ReplyPart {
                    text: String::new(),
                    attachments: vec!["/example/sample.png".into()],
                },
            ],
        ))
    });
    server.join().unwrap();
    if reject_second {
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("reply will not be retried")
        );
        assert_eq!(handled, ["demo"]);
    } else {
        result.unwrap();
        assert_eq!(handled, ["demo", "ping"]);
    }
}

#[test]
fn multipart_sends_in_order_and_preserves_pending_messages() {
    exercise_multipart(false, false);
    exercise_multipart(false, true);
}

#[test]
fn multipart_stops_on_failed_part_without_replay() {
    exercise_multipart(true, false);
}

#[test]
fn formatting_uses_utf16_offsets_and_preserves_line_breaks() {
    let (text, styles) = super::formatting::format_text(
        "\u{1f69a} **A\u{1f600}**\n\u{2022} *\u{e9}* ~old~ ~~gone~~ `AF*1800`",
    );
    assert_eq!(
        text,
        "\u{1f69a} A\u{1f600}\n\u{2022} \u{e9} old gone AF*1800"
    );
    assert_eq!(
        styles,
        [
            "3:3:BOLD",
            "9:1:ITALIC",
            "11:3:STRIKETHROUGH",
            "15:4:STRIKETHROUGH",
            "20:7:MONOSPACE",
        ]
    );
}

#[test]
fn formatting_preserves_literal_and_unmatched_markers() {
    for plain in [
        "",
        "ordinary response\nhttps://example.com/path",
        "* List item\n* Another item\n2*3*4\n**unfinished\nheading**\n***literal***\n~~\n`unfinished\nC:\\temp\n",
    ] {
        let (text, styles) = super::formatting::format_text(plain);
        assert_eq!(text, plain);
        assert!(styles.is_empty());
    }

    let (text, styles) =
        super::formatting::format_text(r"\**literal\** and **a \* b** and `*code*`");
    assert_eq!(text, "**literal** and a * b and *code*");
    assert_eq!(styles, ["16:5:BOLD", "26:6:MONOSPACE"]);
}

#[test]
fn rpc_frame_limits_apply_to_notifications_and_acknowledgments() {
    let limit = super::protocol::MAX_RPC_FRAME_BYTES;
    let ack = r#"{"jsonrpc":"2.0","id":1,"result":{}}"#;
    let frame = format!("{ack}{}\n", " ".repeat(limit - ack.len() - 1));
    let mut reader = io::Cursor::new(frame);
    let mut pending = VecDeque::new();
    read_send_ack(&mut reader, 1, &mut pending).unwrap();

    let oversized = vec![b'x'; limit * 2];
    let mut reader = io::Cursor::new(&oversized);
    assert_eq!(
        read_signal_message(&mut reader).err().unwrap().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(reader.position(), (limit + 1) as u64);

    let mut reader = io::Cursor::new(&oversized);
    assert_eq!(
        read_send_ack(&mut reader, 1, &mut pending)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(reader.position(), (limit + 1) as u64);
    assert!(pending.is_empty());
}

#[test]
fn rpc_reader_rejects_incomplete_and_invalid_utf8_frames() {
    let mut reader = io::Cursor::new(b"{}");
    assert_eq!(
        read_signal_message(&mut reader).err().unwrap().kind(),
        io::ErrorKind::UnexpectedEof
    );
    let mut reader = io::Cursor::new([0xff, b'\n']);
    assert_eq!(
        read_signal_message(&mut reader).err().unwrap().kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn shutdown_interrupts_idle_partial_frame() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    let stop = AtomicBool::new(false);
    let (bot, mut daemon) = UnixStream::pair().unwrap();
    daemon.write_all(b"{\"method\":").unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(350));
            stop.store(true, Ordering::Relaxed);
        });
        run_connection_until(
            bot,
            None,
            &group_activation(),
            &mut |_, _, _| panic!("Partial frame must not become a request"),
            Some(&stop),
        )
        .unwrap();
    });
    // Keep the daemon alive until the client has exited: EOF cannot wake it.
    drop(daemon);
}

#[test]
fn shutdown_finishes_admitted_reply_without_processing_queued_work() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    let stop = AtomicBool::new(false);
    let (bot, daemon) = UnixStream::pair().unwrap();
    daemon
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let server = std::thread::spawn(move || {
        let mut reader = BufReader::new(daemon);
        let notification = serde_json::json!({"method":"receive","params":{"envelope":{
            "sourceNumber":"+15550000001","dataMessage":{"message":"ping"}
        }}});
        writeln!(reader.get_mut(), "{notification}").unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let request: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["params"]["message"], "pong");
        writeln!(reader.get_mut(), "{notification}").unwrap();
        writeln!(
            reader.get_mut(),
            r#"{{"jsonrpc":"2.0","id":1,"result":{{}}}}"#
        )
        .unwrap();
        line.clear();
        // A second reply must never be sent; closing with unread bytes can reset the peer.
        match reader.read_line(&mut line) {
            Ok(0) => {}
            Err(error) if error.kind() == io::ErrorKind::ConnectionReset => {}
            other => panic!("Unexpected second reply: {other:?}"),
        }
    });
    let mut handled = 0;
    run_connection_until(
        bot,
        None,
        &group_activation(),
        &mut |incoming, _, _| {
            handled += 1;
            stop.store(true, Ordering::Relaxed);
            Ok(handle_message(incoming))
        },
        Some(&stop),
    )
    .unwrap();
    server.join().unwrap();
    assert_eq!(handled, 1);
}

#[test]
fn shutdown_preserves_partial_frame_across_idle_timeouts() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    let stop = AtomicBool::new(false);
    let (bot, daemon) = UnixStream::pair().unwrap();
    daemon
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let server = std::thread::spawn(move || {
        let mut reader = BufReader::new(daemon);
        let notification = serde_json::json!({"method":"receive","params":{"envelope":{
            "sourceNumber":"+15550000001","dataMessage":{"message":"ping"}
        }}})
        .to_string();
        reader
            .get_mut()
            .write_all(&notification.as_bytes()[..10])
            .unwrap();
        std::thread::sleep(Duration::from_millis(600));
        writeln!(reader.get_mut(), "{}", &notification[10..]).unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let request: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["params"]["message"], "pong");
        writeln!(
            reader.get_mut(),
            r#"{{"jsonrpc":"2.0","id":1,"result":{{}}}}"#
        )
        .unwrap();
    });
    run_connection_until(
        bot,
        None,
        &group_activation(),
        &mut |incoming, _, _| {
            stop.store(true, Ordering::Relaxed);
            Ok(handle_message(incoming))
        },
        Some(&stop),
    )
    .unwrap();
    server.join().unwrap();
}
