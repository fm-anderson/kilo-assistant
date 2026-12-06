use super::*;
use crate::bot::{
    Destination, IncomingMessage, handle_profile_message_with_answer,
    handle_profile_message_with_runtime,
};
use crate::knowledge::SqliteIndex;
use crate::profile::core::format_manuals;
use crate::smart_rag;

fn bundled(name: &str) -> Profile {
    Profile::from_directory(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("profiles")
            .join(name),
    )
    .unwrap()
}

fn incoming(text: &str, group: bool) -> IncomingMessage {
    IncomingMessage {
        sender: "test-sender".to_string(),
        timestamp: None,
        sender_uuid: None,
        sender_phone: None,
        text: text.to_string(),
        group_id: group.then(|| "test-group".to_string()),
        mentions: Vec::new(),
        has_attachments: false,
    }
}

fn reply(profile: &Profile, text: &str, group: bool, runtime: Option<&Runtime<'_>>) -> String {
    let result =
        handle_profile_message_with_runtime(&incoming(text, group), profile, runtime, |_| {
            panic!("Core commands must not invoke retrieval");
        });
    assert_eq!(
        result.destination,
        if group {
            Destination::Group("test-group".into())
        } else {
            Destination::Direct("test-sender".into())
        }
    );
    result.text
}

#[test]
fn configured_aliases_are_exact_and_deterministic() {
    let fixture = Fixture::with_commands();
    let profile = fixture.load().unwrap();
    for alias in ["/checklist", "CHECK!", "quick-check", " /walkthrough "] {
        assert_eq!(
            profile.route(alias, false),
            profile.route("checklist", false)
        );
    }
    assert_eq!(
        profile.route("What's up?", false),
        profile.route("hello", false)
    );
    assert!(
        profile
            .route("What checks are required for equipment?", false)
            .is_none()
    );
    assert!(profile.route("What is a service ticket?", false).is_none());
    assert!(
        profile
            .route("/not-a-command", false)
            .unwrap()
            .contains("Unknown command")
    );
}

#[test]
fn configured_commands_skip_model_and_preserve_destination() {
    let fixture = Fixture::with_commands();
    let profile = fixture.load().unwrap();
    let message = IncomingMessage {
        sender: "sender".into(),
        timestamp: None,
        sender_uuid: None,
        sender_phone: None,
        text: "quick check".into(),
        group_id: Some("group".into()),
        mentions: vec![],
        has_attachments: false,
    };
    let reply = handle_profile_message_with_answer(&message, &profile, |_| {
        panic!("static command called model")
    });
    assert_eq!(reply.destination, Destination::Group("group".into()));
    assert_eq!(reply.text, "sample response");
}

#[test]
fn document_questions_keep_original_punctuation() {
    let fixture = Fixture::with_commands();
    let profile = fixture.load().unwrap();
    let message = IncomingMessage {
        sender: "sender".into(),
        timestamp: None,
        sender_uuid: None,
        sender_phone: None,
        text: "  Can I use this equipment?  ".into(),
        group_id: None,
        mentions: vec![],
        has_attachments: false,
    };
    let reply = handle_profile_message_with_answer(&message, &profile, |question| {
        assert_eq!(question, "Can I use this equipment?");
        Ok("answer".into())
    });
    assert_eq!(reply.text, "answer");
}

#[test]
fn help_and_specialty_are_profile_specific() {
    let fixture = Fixture::with_commands();
    let local = fixture.load().unwrap();
    let other = bundled("example");
    let help = local.route("menu", false).unwrap();
    assert!(help.contains("/checklist"));
    assert!(!help.contains("/hello"));
    let help = other.route("/help", false).unwrap();
    assert!(help.contains("/contacts"));
    assert!(!help.contains("/checklist"));
    assert!(!other.route("help", true).unwrap().contains("/contacts"));
    assert!(other.route("contacts", true).unwrap().contains("directly"));
    assert!(other.route("hello", false).is_none());
    assert_eq!(
        local.render_instructions("Shop: {{specialty}}"),
        "Shop: Test shop"
    );
    assert_eq!(
        other.render_instructions("Shop: {{specialty}}"),
        "Shop: Example Maintenance Shop"
    );
}

struct Fixture(std::path::PathBuf);
impl Fixture {
    fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "bot-profile-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let fixture = Self(path);
        fixture.write("profile.json", r#"{"version":1,"name":"Test","specialty":"Test shop","features":{"quick_references":true}}"#);
        fixture.write("reply.txt", "sample response");
        fixture
    }
    fn with_commands() -> Self {
        let fixture = Self::new();
        fixture.write("profile.json", r#"{"version":1,"name":"Test","specialty":"Test shop","features":{"quick_references":true,"conversational_responses":true}}"#);
        fixture.write("commands.json", &serde_json::json!([
            {"command":"checklist","description":"Equipment checklist","aliases":["check","quick check","walkthrough"],"kind":"quick_reference","response_file":"reply.txt"},
            {"command":"hello","description":"Greeting","aliases":["whats up"],"kind":"conversation","response_file":"reply.txt"}
        ]).to_string());
        fixture
    }
    fn write(&self, name: &str, text: &str) {
        fs::write(self.0.join(name), text).unwrap();
    }
    fn load(&self) -> io::Result<Profile> {
        Profile::from_directory(&self.0)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn definition(command: &str, alias: &str, file: &str, enabled: bool) -> serde_json::Value {
    serde_json::json!({"command": command,"description":"Test command","aliases":[alias],"kind":"quick_reference","response_file":file,"enabled":enabled})
}

#[test]
fn disabled_commands_do_not_load_content_or_appear_in_help() {
    let f = Fixture::new();
    f.write(
        "commands.json",
        &serde_json::json!([definition("alpha", "alias", "missing.txt", false)]).to_string(),
    );
    let p = f.load().unwrap();
    assert!(!p.route("help", false).unwrap().contains("/alpha"));
    assert_eq!(
        p.route("alias", false).as_deref(),
        Some("This command is disabled.")
    );
    f.write("profile.json", r#"{"version":1,"name":"Test","specialty":"Test shop","features":{"quick_references":false}}"#);
    f.write(
        "commands.json",
        &serde_json::json!([definition("alpha", "alias", "missing.txt", true)]).to_string(),
    );
    assert_eq!(
        f.load().unwrap().route("alpha", false).as_deref(),
        Some("This command is disabled.")
    );
}

#[test]
fn duplicate_and_reserved_aliases_fail_at_startup() {
    let f = Fixture::new();
    for alias in [
        "status",
        "info",
        "manuals",
        "manual",
        "docs",
        "documents",
        "whoami",
        "myid",
        "id",
        "version",
        "about",
        "ping",
        "help",
        "menu",
        "commands",
        "start",
        "auth",
        "auth list",
        "auth-add",
    ] {
        f.write(
            "commands.json",
            &serde_json::json!([definition("alpha", alias, "reply.txt", true)]).to_string(),
        );
        assert!(f.load().is_err(), "Core alias accepted: {alias}");
    }
    for definitions in [
        serde_json::json!([
            definition("alpha", "radio-check", "reply.txt", true),
            definition("beta", "radio check", "reply.txt", true)
        ]),
        serde_json::json!([definition("alpha", "/HELP!", "reply.txt", true)]),
    ] {
        f.write("commands.json", &definitions.to_string());
        assert!(f.load().is_err());
    }
}

#[test]
fn invalid_profile_and_response_files_are_rejected() {
    let f = Fixture::new();
    for file in ["../secret.txt", "/etc/passwd", "missing.txt"] {
        f.write(
            "commands.json",
            &serde_json::json!([definition("alpha", "alias", file, true)]).to_string(),
        );
        assert!(f.load().is_err());
    }
    f.write("reply.txt", " \n");
    f.write(
        "commands.json",
        &serde_json::json!([definition("alpha", "alias", "reply.txt", true)]).to_string(),
    );
    assert!(f.load().is_err());
    f.write(
        "profile.json",
        r#"{"version":2,"name":"Test","specialty":"Test shop"}"#,
    );
    assert!(f.load().is_err());
}

#[test]
fn symlinks_cannot_escape_profile_directory() {
    let f = Fixture::new();
    let outside = Fixture::new();
    std::os::unix::fs::symlink(outside.0.join("reply.txt"), f.0.join("escape.txt")).unwrap();
    f.write(
        "commands.json",
        &serde_json::json!([definition("alpha", "alias", "escape.txt", true)]).to_string(),
    );
    assert!(f.load().is_err());
}

#[test]
fn all_core_aliases_are_local() {
    let profile = Profile::default();
    for command in CoreCommand::ALL {
        let expected = reply(&profile, command.aliases()[0], false, None);
        for alias in command.aliases() {
            assert_eq!(
                reply(
                    &profile,
                    &format!(" /{}! ", alias.to_uppercase()),
                    false,
                    None
                ),
                expected
            );
        }
    }
    assert!(reply(&profile, "status", false, None).contains("**Live runtime:** Unavailable"));
    assert_eq!(
        reply(&profile, "manuals", false, None),
        "Indexed publications are unavailable in this mode."
    );
    assert_eq!(
        reply(&profile, "version", false, None),
        concat!(env!("CARGO_PKG_NAME"), " ", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(
        reply(&profile, "about", false, None),
        "**KILO Assistant** — general document support\n\nI answer questions using authorized indexed documents and provide source citations for my answers.\n\nType **/help** for available commands."
    );
}

#[test]
fn profile_about_and_identity_share_a_local_response() {
    let fixture = Fixture::new();
    fixture.write(
        "profile.json",
        r#"{"version":1,"name":"Test","specialty":"Test shop","about_file":"responses/identity.txt","features":{"conversational_responses":true}}"#,
    );
    fs::create_dir(fixture.0.join("responses")).unwrap();
    fixture.write(
        "responses/identity.txt",
        "  **Local identity**\n\nAsk a question.\n",
    );
    fixture.write(
        "commands.json",
        r#"[{"command":"identity","description":"Assistant identity","aliases":["who are you"],"kind":"conversation","response_file":"responses/identity.txt"}]"#,
    );
    let profile = fixture.load().unwrap();
    // Responses are loaded at startup, not read on every message.
    fixture.write("responses/identity.txt", "Changed on disk");
    for group in [false, true] {
        for text in ["/about", "who are you?"] {
            assert_eq!(
                reply(&profile, text, group, None),
                "**Local identity**\n\nAsk a question."
            );
        }
        assert!(reply(&profile, "/help", group, None).contains("/about"));
    }
}

#[test]
fn profile_about_is_independent_of_optional_features() {
    let fixture = Fixture::new();
    fixture.write(
        "profile.json",
        r#"{"version":1,"name":"Test","specialty":"Test shop"}"#,
    );
    let profile = fixture.load().unwrap();
    assert_eq!(
        reply(&profile, "/about", false, None),
        "**Test** — Test shop\n\nI answer questions using authorized indexed documents and provide source citations for my answers.\n\nType **/help** for available commands."
    );
    fixture.write(
        "profile.json",
        r#"{"version":1,"name":"Test","specialty":"Test shop","about_file":"reply.txt"}"#,
    );
    let profile = fixture.load().unwrap();
    assert_eq!(reply(&profile, "/about", false, None), "sample response");
    assert_eq!(reply(&profile, "/about", true, None), "sample response");
}

#[test]
fn invalid_about_files_fail_at_startup() {
    let fixture = Fixture::new();
    let outside = Fixture::new();
    fixture.write("empty.txt", " \n");
    std::os::unix::fs::symlink(outside.0.join("reply.txt"), fixture.0.join("escape.txt")).unwrap();
    for file in [
        "",
        "missing.txt",
        "empty.txt",
        "../reply.txt",
        "/etc/passwd",
        "escape.txt",
    ] {
        fixture.write(
            "profile.json",
            &serde_json::json!({"version":1,"name":"Test","specialty":"Test shop","about_file":file}).to_string(),
        );
        assert!(
            fixture.load().is_err(),
            "Invalid about_file accepted: {file}"
        );
    }
}

#[test]
fn diagnostic_commands_remain_available_but_hidden_from_help() {
    let profile = Profile::default();
    assert_eq!(
        reply(&profile, "myid", false, None),
        "Your Signal Identity\n\n• ID: Not available\n• Phone: Not available"
    );
    let denied = reply(&profile, "whoami", true, None);
    assert!(denied.contains("directly"));
    assert!(!denied.contains("test-sender"));
    let direct = reply(&profile, "help", false, None);
    let group = reply(&profile, "help", true, None);
    for name in ["ping", "/whoami", "/version"] {
        assert!(!direct.contains(name));
        assert!(!group.contains(name));
    }
    assert_eq!(reply(&profile, "ping", false, None), "pong");
    assert_eq!(reply(&profile, "ping", true, None), "pong");
    for name in ["/help", "/status", "/manuals", "/about"] {
        assert!(direct.contains(name));
        assert!(group.contains(name));
    }
}

#[test]
fn runtime_commands_read_active_index_and_loaded_configuration() {
    assert_eq!(
        format_manuals(&[]),
        "No publications are currently indexed."
    );
    let dir = std::env::temp_dir().join(format!("bot-core-runtime-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(dir.clone());
    let path = dir.join("index.db");
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("PRAGMA user_version=2;
        CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT);
        INSERT INTO settings VALUES ('terminology','{\"aliases\":{}}'), ('concept_rules','{\"rules\":[]}');
        CREATE TABLE documents(id INTEGER PRIMARY KEY, path TEXT);
        INSERT INTO documents(path) VALUES ('/private/dafi24-301.pdf'), ('/private/other.pdf');").unwrap();
    drop(connection);
    let index = SqliteIndex::open(&path).unwrap();
    let runtime = Runtime {
        index: &index,
        rag: smart_rag::Config {
            enabled: false,
            navigation: true,
            completeness: true,
        },
    };
    let profile = Profile::default();
    let status = reply(&profile, "info", false, Some(&runtime));
    assert_eq!(
        status,
        format!(
            "**{} — System Status**\n\n• **Specialty:** {}\n• **Version:** {}\n• **Indexed documents:** 2\n\n**Retrieval**\n• **Smart RAG:** Disabled\n• **Navigation:** Disabled\n• **Completeness:** Disabled",
            profile.name,
            profile.specialty,
            env!("CARGO_PKG_VERSION")
        )
    );
    let manuals = reply(&profile, "docs", false, Some(&runtime));
    assert_eq!(
        manuals,
        "Indexed publications (2):\n• DAFI 24-301\n• other.pdf"
    );
    assert!(!manuals.contains("/private"));
}

#[test]
fn menu_configuration_rejects_invalid_targets_and_duplicate_labels() {
    let f = Fixture::new();
    f.write("profile.json", r#"{"version":1,"name":"Test","specialty":"Test shop","features":{"quick_references":true,"interactive_menus":true}}"#);
    for options in [
        serde_json::json!([]),
        serde_json::json!([{"label":"Missing","command":"missing"}]),
        serde_json::json!([{"label":"Same","command":"alpha"},{"label":"same!","command":"alpha"}]),
        serde_json::json!([{"label":"1","command":"alpha"}]),
    ] {
        f.write(
            "commands.json",
            &serde_json::json!([
                definition("alpha", "alias", "reply.txt", true),
                {"command":"shopmenu","description":"Menu","kind":"menu","options":options}
            ])
            .to_string(),
        );
        assert!(f.load().is_err());
    }
    f.write("commands.json", &serde_json::json!([
        definition("alpha", "alias", "reply.txt", true),
        {"command":"shopmenu","description":"Menu","kind":"menu","options":[{"label":"Option","command":"alpha"}]}
    ]).to_string());
    assert!(
        f.load()
            .unwrap()
            .route("help", false)
            .unwrap()
            .contains("/shopmenu")
    );
}

#[test]
fn multipart_config_validates_files_and_rejects_unsafe_paths() {
    use serde_json::json;
    let fixture = Fixture::new();
    fixture.write("asset.txt", "example asset");
    fixture.write("empty.txt", "");
    let outside = Fixture::new();
    std::os::unix::fs::symlink(outside.0.join("reply.txt"), fixture.0.join("escape.txt")).unwrap();
    for parts in [
        json!([{}]),
        json!([{"response_file":"empty.txt"}]),
        json!([{"attachments":["empty.txt"]}]),
        json!([{"attachments":["missing.txt"]}]),
        json!([{"attachments":["../secret.txt"]}]),
        json!([{"attachments":["/etc/passwd"]}]),
        json!([{"attachments":["escape.txt"]}]),
        json!([{"attachments":["asset.txt","asset.txt","asset.txt","asset.txt","asset.txt"]}]),
        json!(vec![json!({"response_file":"reply.txt"}); 11]),
    ] {
        fixture.write(
            "commands.json",
            &json!([{
                "command":"alpha","description":"Example","kind":"quick_reference","parts":parts
            }])
            .to_string(),
        );
        assert!(fixture.load().is_err(), "accepted invalid parts: {parts}");
    }
    fixture.write(
        "commands.json",
        &json!([{
            "command":"alpha","description":"Example","kind":"quick_reference",
            "response_file":"reply.txt","parts":[{"attachments":["asset.txt"]}]
        }])
        .to_string(),
    );
    assert!(fixture.load().is_err());
    fixture.write(
        "commands.json",
        &json!([{
            "command":"alpha","description":"Example","kind":"quick_reference",
            "parts":[{"response_file":"reply.txt"},{"attachments":["asset.txt"]}]
        }])
        .to_string(),
    );
    let profile = fixture.load().unwrap();
    let index = profile.configured_index("alpha").unwrap();
    let LocalAction::Multipart(parts) = profile.configured_action(index, false, false) else {
        panic!("expected multipart reply");
    };
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].text, "sample response");
    assert!(parts[0].attachments.is_empty());
    assert!(parts[1].text.is_empty());
    assert_eq!(parts[1].attachments.len(), 1);
    assert_eq!(
        Path::new(&parts[1].attachments[0]),
        fixture.0.join("asset.txt").canonicalize().unwrap()
    );
}

#[test]
fn directory_mapping_rejects_unsafe_paths_and_conflicting_commands() {
    let f = Fixture::with_commands();
    f.write("profile.json", r#"{"version":1,"name":"Test","specialty":"Test","features":{"quick_references":true,"organizational_directory":true}}"#);
    let mut mapping = serde_json::json!({"data_file":"records.json","id_field":"id","record_label":"Office","commands":{"lookup":["office {value}"]}});
    f.write("records.json", r#"[{"id":"test"}]"#);
    f.write("directory.json", &mapping.to_string());
    assert!(f.load().is_ok());
    mapping["commands"]["lookup"] = serde_json::json!(["checklist {value}"]);
    f.write("directory.json", &mapping.to_string());
    assert!(f.load().is_err());
    mapping["commands"]["lookup"] = serde_json::json!(["office {value}"]);
    mapping["data_file"] = serde_json::json!("../records.json");
    f.write("directory.json", &mapping.to_string());
    assert!(f.load().is_err());
    mapping["data_file"] = serde_json::json!("records.json");
    mapping["attachments_dir"] = serde_json::json!("images");
    mapping["attachment_fields"] = serde_json::json!(["photo"]);
    fs::create_dir(f.0.join("images")).unwrap();
    f.write("directory.json", &mapping.to_string());
    f.write("records.json", r#"[{"id":"test","photo":"../reply.txt"}]"#);
    assert!(f.load().is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(f.0.join("reply.txt"), f.0.join("images/photo.txt")).unwrap();
        f.write("records.json", r#"[{"id":"test","photo":"photo.txt"}]"#);
        assert!(f.load().is_err());
    }
}

#[test]
fn directory_map_providers_are_optional_ordered_and_validated() {
    let f = Fixture::new();
    f.write("profile.json", r#"{"version":1,"name":"Test","specialty":"Test","features":{"organizational_directory":true}}"#);
    f.write(
        "records.json",
        r#"[{"id":"one","coordinates":"0, 0"},{"id":"two","coordinates":"91, 0"}]"#,
    );
    let mut mapping = serde_json::json!({"data_file":"records.json","id_field":"id","record_label":"Office","coordinates_field":"coordinates","commands":{"lookup":["office {value}"]}});
    let text = |mapping: &serde_json::Value, query: &str| {
        f.write("directory.json", &mapping.to_string());
        let profile = f.load().unwrap();
        let directory = profile.directory.as_ref().unwrap();
        let DirectoryAction::Reply(reply) = directory.action(directory.request(query).unwrap())
        else {
            panic!("expected directory reply");
        };
        reply.text
    };
    assert!(!text(&mapping, "/office one").contains("https://"));
    mapping["map_providers"] = serde_json::json!([]);
    assert!(!text(&mapping, "/office one").contains("https://"));
    mapping["map_providers"] = serde_json::json!(["waze", "google", "apple"]);
    let result = text(&mapping, "/office one");
    assert!(
        result.find("www.waze.com/ul?ll=0,0&navigate=yes").unwrap()
            < result.find("maps.google.com").unwrap()
    );
    assert!(result.find("maps.google.com").unwrap() < result.find("maps.apple.com").unwrap());
    assert!(!text(&mapping, "/office two").contains("https://"));
    mapping["map_providers"] = serde_json::json!(["google"]);
    let result = text(&mapping, "/office one");
    assert!(result.contains("maps.google.com"));
    assert!(!result.contains("maps.apple.com") && !result.contains("waze.com"));
    for providers in [
        serde_json::json!(["unknown"]),
        serde_json::json!(["apple", "apple"]),
    ] {
        mapping["map_providers"] = providers;
        f.write("directory.json", &mapping.to_string());
        assert!(f.load().is_err());
    }
    mapping["map_providers"] = serde_json::json!(["apple"]);
    mapping.as_object_mut().unwrap().remove("coordinates_field");
    f.write("directory.json", &mapping.to_string());
    assert!(f.load().is_err());
}

#[test]
fn directory_messages_support_defaults_overrides_and_validated_placeholders() {
    let f = Fixture::new();
    f.write("profile.json", r#"{"version":1,"name":"Test","specialty":"Test","features":{"organizational_directory":true}}"#);
    f.write("records.json", r#"[{"id":"one","name":"First","category":"test"},{"id":"one","name":"Second","category":"test"}]"#);
    let mut mapping = serde_json::json!({"data_file":"records.json","id_field":"id","record_label":"Office","name_field":"name","group_field":"category","group_label":"Category","commands":{"lookup":["office {value}"],"group":["category {value}"],"groups":["categories"],"list":["offices"]},"messages":{"missing_identifier":"Enter an identifier.","record_not_found":"No {record_label_lower} matches {query}.","multiple_matches":"Choose from {count} entries for {id}.","selection_instructions":"Select a number.","invalid_selection":"Try again.","group_heading":"Members of {group}:","group_entry_count":"{group}: {count} IDs, {entries} entries"}});
    f.write("directory.json", &mapping.to_string());
    let profile = f.load().unwrap();
    let directory = profile.directory.as_ref().unwrap();
    let text = |query| match directory.action(directory.request(query).unwrap()) {
        DirectoryAction::Reply(part) => part.text,
        DirectoryAction::Select(_, prompt) => prompt,
    };
    assert_eq!(text("/office"), "Enter an identifier.");
    assert_eq!(text("/office missing"), "No office matches missing.");
    assert_eq!(text("/office {id}"), "No office matches {id}.");
    let selection = text("/office one");
    assert!(selection.starts_with("Choose from 2 entries for one."));
    assert!(selection.contains("First") && selection.contains("Second"));
    assert!(selection.ends_with("Select a number."));
    assert_eq!(directory.invalid_selection(), "Try again.");
    assert!(text("/category test").contains("Members of test:"));
    assert!(text("/categories").contains("test: 1 IDs, 2 entries"));
    let listing = text("/offices");
    assert!(listing.contains("one") && listing.contains("First / Second"));
    for invalid in [
        serde_json::json!({"unknown_key":"bad"}),
        serde_json::json!({"record_not_found":"{unknown}"}),
        serde_json::json!({"record_not_found":"{count}"}),
        serde_json::json!({"record_not_found":"{query"}),
        serde_json::json!({"record_not_found":" "}),
    ] {
        mapping["messages"] = invalid;
        f.write("directory.json", &mapping.to_string());
        assert!(f.load().is_err());
    }
}

#[test]
fn help_visibility_and_categories_do_not_change_command_routing() {
    let fixture = Fixture::new();
    fixture.write("commands.json", &serde_json::json!([
        {"command":"alpha","description":"First","kind":"quick_reference","help_category":"References","response_file":"reply.txt","aliases":["first alias"]},
        {"command":"hidden","description":"Hidden","kind":"quick_reference","show_in_help":false,"response_file":"reply.txt"},
        {"command":"beta","description":"Second","kind":"quick_reference","help_category":"Other","response_file":"reply.txt","scope":"direct"},
        {"command":"gamma","description":"Third","kind":"quick_reference","help_category":"References","response_file":"reply.txt"},
        {"command":"restricted","description":"Restricted","kind":"quick_reference","access":"authorized","response_file":"reply.txt"}
    ]).to_string());
    let profile = fixture.load().unwrap();
    let help = profile.help_with_access(false, false);
    assert_eq!(help.matches("**References**").count(), 1);
    assert!(help.find("/alpha").unwrap() < help.find("/gamma").unwrap());
    assert!(help.find("/gamma").unwrap() < help.find("/beta").unwrap());
    assert!(!help.contains("/hidden") && !help.contains("first alias"));
    assert!(!help.contains("/restricted"));
    assert!(
        profile
            .help_with_access(false, true)
            .contains("/restricted")
    );
    assert!(!profile.help_with_access(true, true).contains("/beta"));
    assert_eq!(
        profile.route("/hidden", false).as_deref(),
        Some("sample response")
    );
    assert_eq!(
        profile.route("first alias", false).as_deref(),
        Some("sample response")
    );
}

#[test]
fn directory_help_can_be_hidden_without_disabling_lookup() {
    let fixture = Fixture::new();
    fixture.write("profile.json", r#"{"version":1,"name":"Test","specialty":"Test","features":{"organizational_directory":true}}"#);
    fixture.write("records.json", r#"[{"id":"one"}]"#);
    let mut config = serde_json::json!({"data_file":"records.json","id_field":"id","record_label":"Office","commands":{"lookup":["office {value}"]}});
    fixture.write("directory.json", &config.to_string());
    assert!(
        fixture
            .load()
            .unwrap()
            .help_with_access(false, true)
            .contains("/office <value>")
    );
    config["show_in_help"] = serde_json::json!(false);
    fixture.write("directory.json", &config.to_string());
    let profile = fixture.load().unwrap();
    assert!(
        !profile
            .help_with_access(false, true)
            .contains("/office <value>")
    );
    let directory = profile.directory.as_ref().unwrap();
    assert!(matches!(
        directory.action(directory.request("/office one").unwrap()),
        DirectoryAction::Reply(_)
    ));
}
