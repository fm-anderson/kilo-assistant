use super::protocol::{
    parse_signal_notification, read_send_ack, read_signal_message, write_signal_reply,
};
use crate::bot::{Destination, OutgoingMessage, handle_message};
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;

const EXPECTED_DIRECT_HELP: &str = "Document Assistant — general document support\n\nAvailable commands:\n• /help — Command list\n• ping — Connection check\n• /status — System status\n• /manuals — Indexed publications\n• /whoami — Your Signal ID\n• /version — Application version\n• /about — About this assistant\n\nAsk a document question in plain English.";
const EXPECTED_GROUP_HELP: &str = "Document Assistant — general document support\n\nAvailable commands:\n• /help — Command list\n• ping — Connection check\n• /status — System status\n• /manuals — Indexed publications\n• /version — Application version\n• /about — About this assistant\n\nAsk a document question in plain English.";

#[test]
fn group_messages_reply_to_group() {
    let notification = serde_json::json!({
        "method": "receive",
        "params": {
            "envelope": {
                "sourceNumber": "+15550000001",
                "dataMessage": {
                    "message": "!bot ping",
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
        super::GroupActivation::new("bot", None)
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
fn single_account_daemon_omits_account_param() {
    let reply = OutgoingMessage {
        destination: Destination::Direct("+15550000001".to_string()),
        text: "pong".to_string(),
    };
    let mut buffer = Vec::new();
    write_signal_reply(&mut buffer, None, &reply, 7).unwrap();
    let request: serde_json::Value = serde_json::from_slice(&buffer).unwrap();

    assert!(request["params"].get("account").is_none());
    assert_eq!(
        request["params"]["recipient"],
        serde_json::json!(["+15550000001"])
    );
    assert_eq!(request["params"]["message"], "pong");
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
    use super::socket::run_connection;
    use std::time::Duration;

    let activation = super::GroupActivation::new("bot", None).unwrap();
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
            assert_eq!(request["params"]["message"], expected_reply);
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
    super::GroupActivation::new("bot", Some(BOT_NUMBER.to_string())).unwrap()
}

#[test]
fn group_prefix_must_be_an_exact_leading_command() {
    let activation = group_activation();
    for (text, expected) in [
        ("!bot ping", Some("ping")),
        ("  !BOT\t/help  ", Some("/help")),
        ("!bot", Some("")),
        ("ping", None),
        ("/help", None),
        ("@bot ping", None),
        ("!botbot ping", None),
        ("hello !bot ping", None),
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
            "\u{fffc} !Bot ping",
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
    let no_account = super::GroupActivation::new("bot", None).unwrap();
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
    for text in ["ping", "/help", "What is SF 91?", "!bot ping"] {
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
    for name in ["", "!bot", "two words", "bot.bot"] {
        assert!(super::GroupActivation::new(name, None).is_err());
    }
    assert!(super::GroupActivation::new("Bot_2-test", Some(BOT_NUMBER.to_string())).is_ok());
}

#[test]
fn socket_ignores_unaddressed_group_traffic_including_queued_notifications() {
    use super::socket::run_connection;
    use std::time::Duration;

    let (bot, daemon) = UnixStream::pair().unwrap();
    let timeout = Some(Duration::from_secs(2));
    bot.set_read_timeout(timeout).unwrap();
    daemon.set_read_timeout(timeout).unwrap();
    let daemon_thread = std::thread::spawn(move || {
        let mut reader = BufReader::new(daemon);
        for text in ["ping", "!bot ping"] {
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
        assert_eq!(request["params"]["message"], EXPECTED_GROUP_HELP);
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
    use super::socket::run_connection;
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
                            "pong"
                        } else {
                            EXPECTED_DIRECT_HELP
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
