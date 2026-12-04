mod answering;
mod bot;
mod cli_options;
mod commands;
mod context_eval;
mod document_map;
mod document_summary;
mod evaluation_common;
mod ingestion;
mod knowledge;
mod llm;
mod navigation;
mod profile;
mod security;
mod signal;
mod smart_rag;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    let Some(command) = args.first().map(String::as_str) else {
        eprintln!(
            "Usage: signal-knowledge-bot <message | --signal-json | --mock-daemon | --socket-client>"
        );
        std::process::exit(1);
    };

    match command {
        "ingest" | "--ingest" => {
            if args.len() == 2 && matches!(args[1].as_str(), "--help" | "-h") {
                println!("{}", ingestion::usage());
                return;
            }
            if let Err(error) = ingestion::run(&args) {
                eprintln!("Ingestion failed: {error}");
                std::process::exit(1);
            }
        }
        "--mock-daemon" => commands::signal::mock_daemon(&args),
        "--socket-client" => commands::signal::socket_client(&args),
        "--signal-json" => commands::signal::signal_json(&args),
        "--inspect-pdf" => commands::documents::inspect_pdf(&args),
        "--search-pdf" => commands::search::search_pdf(&args),
        "--search-dir" => commands::search::search_dir(&args),
        "--eval-retrieval" => commands::evaluation::eval_retrieval(&args),
        "--contextualize-index" => commands::generation::contextualize_index(&args),
        "--build-index" => commands::search::build_index(&args),
        "--ask" => commands::search::ask(&args),
        "--search-index" => commands::search::search_index(&args),
        "--document-catalog" => commands::documents::catalog(&args),
        "--document-outline" => commands::documents::outline(&args),
        "--summarize-documents" => commands::generation::summarize_documents(&args),
        "--inspect-section-excerpt" => commands::documents::inspect_section_excerpt(&args),
        "--document-summaries" => commands::documents::document_summaries(&args),
        "--eval-context" => commands::evaluation::eval_context(&args),
        "--eval-index" => commands::evaluation::eval_index(&args),
        _ => {
            let incoming = bot::IncomingMessage {
                sender: "test-user".to_string(),
                timestamp: None,
                sender_uuid: None,
                sender_phone: None,
                text: args.join(" "),
                group_id: None,
                mentions: Vec::new(),
                has_attachments: false,
            };

            let profile = commands::load_profile();
            let outgoing = bot::handle_profile_message(&incoming, &profile);

            println!("Destination: {:?}", outgoing.destination);
            println!("Reply: {}", outgoing.text);
        }
    }
}
