use super::{load_answering_instructions, load_language_model, load_profile, load_rag_config};
use crate::{answering, bot, knowledge, signal};
use std::path::Path;
use std::time::Instant;

pub(crate) fn mock_daemon(args: &[String]) {
    if args.len() != 2 {
        eprintln!("Usage: signal-knowledge-bot --mock-daemon <socket-path>");
        std::process::exit(1);
    }

    if let Err(error) = signal::run_mock_daemon(Path::new(&args[1])) {
        eprintln!("Mock daemon error: {error}");
        std::process::exit(1);
    }
}

pub(crate) fn socket_client(args: &[String]) {
    if args.len() != 3 {
        eprintln!("Usage: signal-knowledge-bot --socket-client <socket-path> <database.db>");
        std::process::exit(1);
    }

    let profile = load_profile();
    profile.log();
    let instructions = load_answering_instructions(&profile);

    let index = match knowledge::SqliteIndex::open(Path::new(&args[2])) {
        Ok(index) => index,
        Err(error) => {
            eprintln!("Failed to open index: {error}");
            std::process::exit(1);
        }
    };

    let model = load_language_model();
    let rag_config = load_rag_config();

    let runtime = crate::profile::Runtime {
        index: &index,
        rag: rag_config,
    };

    let mut security = match crate::security::Security::load(Path::new(&args[2])) {
        Ok(security) => security,
        Err(error) => {
            eprintln!("Security configuration failed: {error}");
            std::process::exit(1);
        }
    };

    let result = signal::run_socket_client(Path::new(&args[1]), |incoming, session, first| {
        if first {
            security.resolve_admins(session)?;
        }
        Ok(security.handle(
            incoming,
            &profile,
            Some(&runtime),
            session,
            |question, session| {
                let answer = session.with_feedback(incoming, || {
                    let started = Instant::now();
                    let result =
                        answering::answer(&index, &model, question, &instructions, rag_config);
                    eprintln!(
                        "Retrieval and answer stage: {:.2}s",
                        started.elapsed().as_secs_f64()
                    );
                    let success = result
                        .as_ref()
                        .is_ok_and(|answer| !answer.text.trim().is_empty());
                    (result, success)
                });
                match answer {
                    Ok(answer) => Ok(answer.text),
                    Err(error) => {
                        eprintln!("Document answering failed: {error}");
                        Ok(error.user_message().to_string())
                    }
                }
            },
        ))
    });

    if let Err(error) = result {
        eprintln!("Socket client error: {error}");
        std::process::exit(1);
    }
}

pub(crate) fn signal_json(args: &[String]) {
    let raw_json = args[1..].join(" ");

    let activation = match signal::GroupActivation::load() {
        Ok(activation) => activation,
        Err(error) => {
            eprintln!("Signal configuration error: {error}");
            std::process::exit(1);
        }
    };

    match signal::parse_signal_notification(&raw_json) {
        Some(mut incoming) => {
            if !activation.prepare(&mut incoming) {
                println!("Group message ignored");
                return;
            }
            let profile = load_profile();
            let outgoing = bot::handle_profile_message(&incoming, &profile);

            println!("Destination: {:?}", outgoing.destination);
            println!("Reply: {}", outgoing.text);
        }
        None => {
            eprintln!("Invalid or unsupported Signal notification");
            std::process::exit(1);
        }
    }
}
