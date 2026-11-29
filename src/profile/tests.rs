use super::*;
use crate::bot::{Destination, IncomingMessage, handle_profile_message_with_answer};

fn bundled(name: &str) -> Profile {
    Profile::from_directory(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("profiles")
            .join(name),
    )
    .unwrap()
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
        text: "quick check".into(),
        group_id: Some("group".into()),
        mentions: vec![],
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
        text: "  Can I use this equipment?  ".into(),
        group_id: None,
        mentions: vec![],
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
