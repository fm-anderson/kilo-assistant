use super::authorization::identity;
use super::cooldown::MAX_QUESTION_BYTES;
use super::store::STATE_APPLICATION_ID;
use super::*;
use crate::bot::Destination;
use crate::profile::Profile;
use rusqlite::{Connection, params};
use std::time::Instant;

fn new_security(
    db: Connection,
    admins: HashSet<String>,
    duration: Duration,
) -> io::Result<Security> {
    Ok(Security::new(Store::new(db)?, admins, duration))
}

const ADMIN: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const USER: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
const OTHER: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const PHONE: &str = "+15550000001";

fn message(text: &str, uuid: Option<&str>, phone: Option<&str>, group: bool) -> IncomingMessage {
    IncomingMessage {
        sender: uuid.or(phone).unwrap_or("unverified-sender").into(),
        timestamp: None,
        sender_uuid: uuid.map(str::to_owned),
        sender_phone: phone.map(str::to_owned),
        text: text.into(),
        group_id: group.then(|| "test-group".into()),
        mentions: Vec::new(),
        has_attachments: false,
    }
}

fn security(admins: Option<&str>, secs: u64) -> Security {
    new_security(
        Connection::open_in_memory().unwrap(),
        admin_set(admins).unwrap(),
        Duration::from_secs(secs),
    )
    .unwrap()
}

#[derive(Default)]
struct MockTransport {
    phones: HashMap<String, String>,
    welcomed: Vec<(String, String)>,
    fail_welcome: bool,
}

impl AuthorizationTransport for MockTransport {
    fn resolve_phone(&mut self, phone: &str) -> io::Result<Option<String>> {
        Ok(self.phones.get(phone).cloned())
    }
    fn welcome(&mut self, uuid: &str, text: &str) -> io::Result<()> {
        self.welcomed.push((uuid.to_owned(), text.to_owned()));
        if self.fail_welcome {
            Err(io::Error::other("mock send failed"))
        } else {
            Ok(())
        }
    }
}

fn command(
    security: &mut Security,
    text: &str,
    uuid: Option<&str>,
    phone: Option<&str>,
    group: bool,
) -> String {
    security
        .command(
            &message(text, uuid, phone, group),
            "Example Assistant",
            &mut MockTransport::default(),
        )
        .unwrap()
}

#[test]
fn validates_security_settings_and_identity_formats() {
    assert_eq!(identity(&ADMIN.to_uppercase()).as_deref(), Some(ADMIN));
    assert_eq!(identity(PHONE).as_deref(), Some(PHONE));
    for bad in [
        "1234567890",
        "+01234567890",
        "+1 5550000001",
        "user",
        "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaz",
    ] {
        assert!(identity(bad).is_none());
        assert!(admin_set(Some(bad)).is_err());
    }
    assert_eq!(
        admin_set(Some(&format!("{ADMIN}, {PHONE}"))).unwrap().len(),
        2
    );
    assert!(admin_set(Some(&format!("{ADMIN},"))).is_err());
    assert!(admin_set(None).unwrap().is_empty());
    assert_eq!(cooldown_seconds(None).unwrap(), DEFAULT_COOLDOWN_SECS);
    assert_eq!(cooldown_seconds(Some("0")).unwrap(), 0);
    assert_eq!(cooldown_seconds(Some("3600")).unwrap(), 3600);
    for bad in ["-1", "3601", "abc", "1.5"] {
        assert!(cooldown_seconds(Some(bad)).is_err());
    }
}

#[test]
fn authorization_grants_and_revocations_survive_reopening() {
    let directory =
        std::env::temp_dir().join(format!("signal-bot-auth-test-{}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(directory.clone());
    let path = directory.join("bot.db");
    let open = || {
        new_security(
            Connection::open(&path).unwrap(),
            admin_set(Some(ADMIN)).unwrap(),
            Duration::ZERO,
        )
        .unwrap()
    };
    let user = message("/auth check", Some(USER), None, false);
    {
        let mut security = open();
        assert_eq!(security.role(&user).unwrap(), Role::Public);
        assert_eq!(
            command(
                &mut security,
                &format!("/auth add {USER} Example User"),
                Some(ADMIN),
                None,
                false
            ),
            "Authorization granted.\nWelcome message accepted by Signal."
        );
        assert_eq!(security.role(&user).unwrap(), Role::Authorized);
        assert!(
            command(&mut security, "/auth list", Some(ADMIN), None, false).contains("Example User")
        );
    }
    {
        let mut security = open();
        assert_eq!(security.role(&user).unwrap(), Role::Authorized);
        assert_eq!(
            command(
                &mut security,
                &format!("/auth remove {USER}"),
                Some(ADMIN),
                None,
                false
            ),
            "Authorization removed."
        );
    }
    assert_eq!(open().role(&user).unwrap(), Role::Public);
}

#[test]
fn rejects_unrelated_state_databases() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE documents (id INTEGER PRIMARY KEY)")
        .unwrap();
    assert!(new_security(db, HashSet::new(), Duration::ZERO).is_err());
    let db = Connection::open_in_memory().unwrap();
    db.pragma_update(None, "application_id", STATE_APPLICATION_ID)
        .unwrap();
    db.pragma_update(None, "user_version", 99).unwrap();
    assert!(new_security(db, HashSet::new(), Duration::ZERO).is_err());
}

#[test]
fn management_is_admin_only_and_direct_only() {
    let mut security = security(Some(ADMIN), 10);
    let add = format!("/auth add {USER}");
    for text in [&add[..], "/auth list", "/auth remove +15550000001", "/auth"] {
        assert_eq!(
            command(&mut security, text, Some(USER), None, false),
            "This command requires administrator access."
        );
        assert_eq!(
            command(&mut security, text, Some(ADMIN), None, true),
            "Please message me directly to use this command."
        );
    }
    assert_eq!(
        command(&mut security, "/auth check", Some(USER), None, false),
        "Access level: Public"
    );
    assert_eq!(
        command(&mut security, "/auth check", Some(ADMIN), None, false),
        "Access level: Administrator"
    );
    assert_eq!(
        command(&mut security, "/auth check", Some(ADMIN), None, true),
        "Please message me directly to use this command."
    );
    assert_eq!(
        security
            .role(&message("", Some(USER), None, false))
            .unwrap(),
        Role::Public
    );
    assert!(
        command(
            &mut security,
            &format!("/auth remove {ADMIN}"),
            Some(ADMIN),
            None,
            false
        )
        .contains("SIGNAL_ADMIN_NUMBERS")
    );
}

#[test]
fn phone_based_permissions_require_resolved_uuid() {
    let mut security = security(Some(PHONE), 10);
    let user = message("/auth list", Some(USER), None, false);
    let visible_phone = message("/auth list", Some(OTHER), Some(PHONE), false);
    assert_eq!(security.role(&user).unwrap(), Role::Public);
    assert_eq!(security.role(&visible_phone).unwrap(), Role::Public);
    let mut transport = MockTransport::default();
    transport.phones.insert(PHONE.into(), USER.into());
    security.resolve_admins(&mut transport).unwrap();
    assert_eq!(security.role(&user).unwrap(), Role::Administrator);
    assert_eq!(security.role(&visible_phone).unwrap(), Role::Public);
    assert_eq!(
        command(&mut security, "/auth list", Some(USER), None, false),
        format!("Authorized users\n• {PHONE} — Admin\nNo entries on this page.")
    );
    transport.phones.clear();
    security.resolve_admins(&mut transport).unwrap();
    assert_eq!(security.role(&user).unwrap(), Role::Public);
}

#[test]
fn linked_grants_use_uuid_and_revoke_by_either_identifier() {
    let mut security = security(Some(ADMIN), 10);
    let mut transport = MockTransport::default();
    transport.phones.insert(PHONE.into(), USER.into());
    let admin = |text: &str| message(text, Some(ADMIN), None, false);
    let user = message("/auth check", Some(USER), None, false);
    let add = format!("/auth add {PHONE} Example User");
    let result = security
        .command(&admin(&add), "Example Assistant", &mut transport)
        .unwrap();
    assert!(result.contains("Authorization granted"));
    assert_eq!(security.role(&user).unwrap(), Role::Authorized);
    assert_eq!(
        security
            .role(&message("", Some(OTHER), Some(PHONE), false))
            .unwrap(),
        Role::Public
    );
    assert_eq!(transport.welcomed.len(), 1);
    assert_eq!(transport.welcomed[0].0, USER);
    assert!(
        transport.welcomed[0]
            .1
            .contains("Welcome to Example Assistant!")
    );
    let list = command(&mut security, "/auth list", Some(ADMIN), None, false);
    assert!(list.contains(&format!("• {PHONE} — Example User")));
    assert!(!list.contains(USER));
    assert!(!list.contains(ADMIN));
    assert!(
        security
            .command(
                &admin(&format!("/auth add {USER}")),
                "Example Assistant",
                &mut transport
            )
            .unwrap()
            .contains("updated")
    );
    assert_eq!(transport.welcomed.len(), 1);
    transport.phones.insert(PHONE.into(), OTHER.into());
    assert!(
        security
            .command(&admin(&add), "Example Assistant", &mut transport)
            .unwrap()
            .contains("already linked")
    );
    assert_eq!(security.role(&user).unwrap(), Role::Authorized);
    assert_eq!(
        security
            .role(&message("", Some(OTHER), None, false))
            .unwrap(),
        Role::Public
    );
    assert_eq!(
        command(
            &mut security,
            &format!("/auth remove {PHONE}"),
            Some(ADMIN),
            None,
            false
        ),
        "Authorization removed."
    );
    assert_eq!(security.role(&user).unwrap(), Role::Public);
    transport.phones.insert(PHONE.into(), USER.into());
    security
        .command(&admin(&add), "Example Assistant", &mut transport)
        .unwrap();
    assert_eq!(
        command(
            &mut security,
            &format!("/auth remove {USER}"),
            Some(ADMIN),
            None,
            false
        ),
        "Authorization removed."
    );
    assert_eq!(security.role(&user).unwrap(), Role::Public);
    assert!(!command(&mut security, "/auth list", Some(ADMIN), None, false).contains(PHONE));
}

#[test]
fn lookup_failure_does_not_grant_and_notification_failure_keeps_grant() {
    let mut security = security(Some(ADMIN), 10);
    let mut transport = MockTransport {
        fail_welcome: true,
        ..Default::default()
    };
    let add = message(&format!("/auth add {PHONE}"), Some(ADMIN), None, false);
    assert!(
        security
            .command(&add, "Example Assistant", &mut transport)
            .unwrap()
            .contains("Could not resolve")
    );
    assert!(transport.welcomed.is_empty());
    assert!(command(&mut security, "/auth list", Some(ADMIN), None, false).contains("No entries"));
    transport.phones.insert(PHONE.into(), USER.into());
    assert!(
        security
            .command(&add, "Example Assistant", &mut transport)
            .unwrap()
            .contains("Authorization remains active")
    );
    assert_eq!(
        security
            .role(&message("", Some(USER), None, false))
            .unwrap(),
        Role::Authorized
    );
}

#[test]
fn legacy_database_preserves_uuid_and_requires_phone_resolution() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE authorized_users (identity TEXT PRIMARY KEY NOT NULL, label TEXT NOT NULL DEFAULT '')").unwrap();
    db.execute("INSERT INTO authorized_users(identity,label) VALUES (?1,'Legacy UUID'),(?2,'Legacy Phone')", params![USER, PHONE]).unwrap();
    db.pragma_update(None, "application_id", STATE_APPLICATION_ID)
        .unwrap();
    db.pragma_update(None, "user_version", 1).unwrap();
    let mut security = new_security(db, admin_set(Some(ADMIN)).unwrap(), Duration::ZERO).unwrap();
    assert_eq!(
        security
            .role(&message("", Some(USER), None, false))
            .unwrap(),
        Role::Authorized
    );
    assert_eq!(
        security
            .role(&message("", Some(OTHER), Some(PHONE), false))
            .unwrap(),
        Role::Public
    );
    let list = command(&mut security, "/auth list", Some(ADMIN), None, false);
    assert!(
        list.contains("Legacy UUID")
            && list.contains("Legacy Phone")
            && list.contains("Pending resolution")
    );
    let mut transport = MockTransport::default();
    transport.phones.insert(PHONE.into(), OTHER.into());
    security
        .command(
            &message(&format!("/auth add {PHONE}"), Some(ADMIN), None, false),
            "Example Assistant",
            &mut transport,
        )
        .unwrap();
    assert_eq!(
        security
            .role(&message("", Some(OTHER), None, false))
            .unwrap(),
        Role::Authorized
    );
    assert!(
        command(&mut security, "/auth list", Some(ADMIN), None, false).contains("Legacy Phone")
    );
}

#[test]
fn cooldown_expires_and_rejects_new_entries_at_capacity() {
    let mut cooldown = Cooldown {
        duration: Duration::from_secs(10),
        recent: HashMap::new(),
        capacity: 1,
    };
    let now = Instant::now();
    assert!(cooldown.blocked(USER, now).is_none());
    cooldown.recent.insert(USER.into(), now);
    assert!(
        cooldown
            .blocked(USER, now + Duration::from_millis(1500))
            .unwrap()
            .contains("9s")
    );
    assert!(cooldown.blocked(OTHER, now).unwrap().contains("busy"));
    assert_eq!(cooldown.recent.len(), 1);
    assert!(
        cooldown
            .blocked(OTHER, now + Duration::from_secs(10))
            .is_none()
    );
    assert!(cooldown.recent.is_empty());
}

#[test]
fn cooldown_is_shared_across_conversations_and_skips_local_commands() {
    let mut security = security(Some(ADMIN), 10);
    let profile = Profile::default();
    let question = "What is SF 91?";
    let never: fn(&str, &mut MockTransport) -> io::Result<String> =
        |_, _| panic!("must not invoke answering");
    let local = security.handle(
        &message("ping", Some(USER), None, false),
        &profile,
        None,
        &mut MockTransport::default(),
        never,
    );
    assert_eq!(local.text, "pong");
    let short = security.handle(
        &message("SF 91", Some(USER), None, false),
        &profile,
        None,
        &mut MockTransport::default(),
        never,
    );
    assert!(short.text.contains("complete question"));
    let first = security.handle(
        &message(question, Some(USER), Some(PHONE), false),
        &profile,
        None,
        &mut MockTransport::default(),
        |_, _| Ok("answer".into()),
    );
    assert_eq!(first.text, "answer");
    let blocked = security.handle(
        &message(question, Some(USER), None, true),
        &profile,
        None,
        &mut MockTransport::default(),
        never,
    );
    assert!(blocked.text.contains("Please wait"));
    assert_eq!(blocked.destination, Destination::Group("test-group".into()));
    let help = security.handle(
        &message("/help", Some(USER), None, false),
        &profile,
        None,
        &mut MockTransport::default(),
        never,
    );
    assert!(help.text.contains("/auth check"));
    assert!(!help.text.contains("Manage authorization"));
    let admin_help = security.handle(
        &message("/help", Some(ADMIN), None, false),
        &profile,
        None,
        &mut MockTransport::default(),
        never,
    );
    assert!(admin_help.text.contains("Manage authorization"));
    let group_help = security.handle(
        &message("/help", Some(ADMIN), None, true),
        &profile,
        None,
        &mut MockTransport::default(),
        never,
    );
    assert!(!group_help.text.contains("/auth"));
    let other = security.handle(
        &message(question, Some(OTHER), None, true),
        &profile,
        None,
        &mut MockTransport::default(),
        |_, _| Ok("other answer".into()),
    );
    assert_eq!(other.text, "other answer");
    for _ in 0..2 {
        assert_eq!(
            security
                .handle(
                    &message(question, Some(ADMIN), None, false),
                    &profile,
                    None,
                    &mut MockTransport::default(),
                    |_, _| Ok("admin answer".into())
                )
                .text,
            "admin answer"
        );
    }
    assert_eq!(security.cooldown.recent.len(), 2);
}

#[test]
fn cooldown_counts_failed_attempts_and_handles_disabled_mode() {
    let mut security = security(None, 10);
    let profile = Profile::default();
    let user = message("What is SF 91?", Some(USER), None, false);
    let missing = message("What is SF 91?", None, None, false);
    let never: fn(&str, &mut MockTransport) -> io::Result<String> =
        |_, _| panic!("must not invoke answering");
    assert!(
        security
            .handle(
                &missing,
                &profile,
                None,
                &mut MockTransport::default(),
                never
            )
            .text
            .contains("identity is unavailable")
    );
    let long = message(
        &format!("What is {}?", "x".repeat(MAX_QUESTION_BYTES)),
        Some(USER),
        None,
        false,
    );
    assert!(
        security
            .handle(&long, &profile, None, &mut MockTransport::default(), never)
            .text
            .contains("too long")
    );
    assert!(security.cooldown.recent.is_empty());
    security.handle(
        &user,
        &profile,
        None,
        &mut MockTransport::default(),
        |_, _| Err(io::Error::other("test failure")),
    );
    assert!(
        security
            .handle(&user, &profile, None, &mut MockTransport::default(), never)
            .text
            .contains("Please wait")
    );
    security.cooldown.duration = Duration::ZERO;
    assert_eq!(
        security
            .handle(
                &user,
                &profile,
                None,
                &mut MockTransport::default(),
                |_, _| Ok("answer".into())
            )
            .text,
        "answer"
    );
}

fn menu_profile() -> Profile {
    Profile::from_directory(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("profiles/example"),
    )
    .unwrap()
}

fn menu_message(
    security: &mut Security,
    profile: &Profile,
    text: &str,
    uuid: &str,
    group: bool,
) -> String {
    security
        .handle(
            &message(text, Some(uuid), None, group),
            profile,
            None,
            &mut MockTransport::default(),
            |_, _| panic!("menu must not invoke RAG"),
        )
        .text
}

#[test]
fn menu_selections_are_local_and_isolated() {
    let profile = menu_profile();
    let mut security = security(Some(ADMIN), 10);
    let send = |security: &mut Security, text, uuid, group| {
        menu_message(security, &profile, text, uuid, group)
    };
    send(&mut security, "/shopmenu", USER, false);
    assert!(send(&mut security, "1", OTHER, false).contains("complete question"));
    assert!(send(&mut security, "1", USER, true).contains("complete question"));
    assert!(send(&mut security, "9", USER, false).contains("Invalid option"));
    assert_eq!(
        send(&mut security, "1", USER, false),
        profile.route("contacts", false).unwrap()
    );
    assert!(send(&mut security, "1", USER, false).contains("complete question"));
    send(&mut security, "shopmenu", USER, false);
    assert_eq!(
        send(&mut security, "Contact instructions", USER, false),
        profile.route("contacts", false).unwrap()
    );
    assert!(send(&mut security, "shopmenu", USER, true).contains("directly"));
}

#[test]
fn menus_cancel_and_new_commands_replace_sessions() {
    let profile = menu_profile();
    let mut security = security(None, 10);
    let send = |security: &mut Security, text| menu_message(security, &profile, text, USER, false);
    send(&mut security, "shopmenu");
    assert_eq!(send(&mut security, "/cancel"), "Menu cancelled.");
    assert_eq!(send(&mut security, "cancel"), "No active menu.");
    send(&mut security, "shopmenu");
    assert_eq!(send(&mut security, "ping"), "pong");
    assert!(send(&mut security, "1").contains("complete question"));
    send(&mut security, "shopmenu");
    send(&mut security, "shopmenu");
    assert!(send(&mut security, "1").contains("representative"));
}

#[test]
fn menu_access_is_rechecked_after_revocation_and_direct_invocation_is_protected() {
    let profile = menu_profile();
    let mut security = security(Some(ADMIN), 10);
    assert!(
        menu_message(&mut security, &profile, "/authorized-info", USER, false)
            .contains("requires authorized")
    );
    assert!(
        profile
            .route("authorized-info", false)
            .unwrap()
            .contains("requires authorized")
    );
    command(
        &mut security,
        &format!("/auth add {USER} Test User"),
        Some(ADMIN),
        None,
        false,
    );
    assert!(
        menu_message(&mut security, &profile, "authorized-info", USER, false)
            .contains("Example authorized-user instructions")
    );
    menu_message(&mut security, &profile, "shopmenu", USER, false);
    command(
        &mut security,
        &format!("/auth remove {USER}"),
        Some(ADMIN),
        None,
        false,
    );
    assert!(
        menu_message(&mut security, &profile, "2", USER, false).contains("requires authorized")
    );
    menu_message(&mut security, &profile, "shopmenu", ADMIN, false);
    assert!(
        menu_message(
            &mut security,
            &profile,
            "Authorized instructions",
            ADMIN,
            false
        )
        .contains("Example authorized-user instructions")
    );
}

#[test]
fn sessions_expire_without_extending_on_reads() {
    use super::sessions::{Session, Sessions};
    let mut sessions = Sessions::default();
    let key = Sessions::key(&message("shopmenu", Some(USER), None, false)).unwrap();
    let now = Instant::now();
    assert!(sessions.open(key.clone(), Session::Menu(0), now));
    assert_eq!(
        sessions.get(&key, now + Duration::from_secs(299)),
        Some(Session::Menu(0))
    );
    assert_eq!(sessions.get(&key, now + Duration::from_secs(300)), None);
    assert!(!sessions.close(&key));
}

#[test]
fn attachment_input_is_rejected_before_commands_and_cooldown() {
    let profile = menu_profile();
    let mut security = security(Some(ADMIN), 10);
    for text in ["", "/auth add invalid", "What is SF 91?", "/shopmenu", "1"] {
        let mut incoming = message(text, Some(ADMIN), None, false);
        incoming.has_attachments = true;
        let reply = security.handle(
            &incoming,
            &profile,
            None,
            &mut MockTransport::default(),
            |_, _| panic!("attachment must not invoke RAG"),
        );
        assert_eq!(reply.text, crate::bot::ATTACHMENT_UNSUPPORTED);
        assert!(reply.attachments.is_empty());
        assert!(reply.followups.is_empty());
    }
    assert!(security.cooldown.recent.is_empty());
    assert!(menu_message(&mut security, &profile, "1", ADMIN, false).contains("complete question"));
}

#[test]
fn multipart_commands_and_menu_options_preserve_access_checks() {
    let profile = menu_profile();
    let mut security = security(Some(ADMIN), 10);
    let send = |security: &mut Security, text: &str, user: &str, group: bool| {
        security.handle(
            &message(text, Some(user), None, group),
            &profile,
            None,
            &mut MockTransport::default(),
            |_, _| panic!("multipart must not invoke RAG"),
        )
    };
    let denied = send(&mut security, "/attachment-demo", USER, false);
    assert!(denied.text.contains("requires authorized"));
    assert!(denied.attachments.is_empty() && denied.followups.is_empty());
    send(&mut security, "/shopmenu", USER, false);
    let denied = send(&mut security, "3", USER, false);
    assert!(denied.text.contains("requires authorized"));
    assert!(denied.attachments.is_empty() && denied.followups.is_empty());
    let denied = send(&mut security, "/attachment-demo", ADMIN, true);
    assert!(denied.text.contains("directly"));
    assert!(denied.attachments.is_empty() && denied.followups.is_empty());
    for text in ["/attachment-demo", "3"] {
        send(&mut security, "/shopmenu", ADMIN, false);
        let reply = send(&mut security, text, ADMIN, false);
        assert!(reply.text.contains("Two sample files"));
        assert!(reply.attachments.is_empty());
        assert_eq!(reply.followups.len(), 2);
        assert!(reply.followups[0].text.contains("sample text file"));
        assert!(reply.followups[0].attachments[0].ends_with("sample.txt"));
        assert!(reply.followups[1].text.is_empty());
        assert!(reply.followups[1].attachments[0].ends_with("sample.png"));
    }
    assert!(security.cooldown.recent.is_empty());
}

#[test]
fn directory_lookup_and_grouping_stay_local_and_require_access() {
    let profile = menu_profile();
    let mut security = security(Some(ADMIN), 10);
    for query in [
        "/office reception",
        "/offices",
        "/categories",
        "/category services",
    ] {
        assert!(
            menu_message(&mut security, &profile, query, USER, false)
                .contains("requires authorized")
        );
        assert!(menu_message(&mut security, &profile, query, ADMIN, true).contains("directly"));
    }
    let office = menu_message(&mut security, &profile, "/office reception", ADMIN, false);
    assert!(office.contains("Sample Reception"));
    assert!(office.contains("(202) 555-0105"));
    assert!(office.contains("Hours") && office.contains("Weekdays 0800-1600"));
    assert!(
        menu_message(&mut security, &profile, "/category services", ADMIN, false)
            .contains("Sample Records")
    );
    assert!(
        menu_message(&mut security, &profile, "/categories", ADMIN, false).contains("services")
    );
    assert!(
        menu_message(&mut security, &profile, "/office missing", ADMIN, false)
            .contains("No office matches missing")
    );
    assert!(security.cooldown.recent.is_empty());
}

const TRUSTED_GROUP: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
const OTHER_GROUP: &str = "BAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

#[test]
fn trusted_group_ids_are_validated_and_case_sensitive() {
    assert!(group_set(None).unwrap().is_empty());
    let ids = group_set(Some(&format!("{TRUSTED_GROUP}, {OTHER_GROUP}"))).unwrap();
    assert_eq!(ids.len(), 2);
    assert!(ids.contains(TRUSTED_GROUP));
    assert!(!ids.contains(&TRUSTED_GROUP.to_lowercase()));
    for invalid in [
        "Family group",
        "test-group",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA!",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "AAAAAAAAAAAAAAAAAAAAAA=",
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=,",
    ] {
        assert!(group_set(Some(invalid)).is_err(), "accepted {invalid}");
    }
    assert!(group_set(Some("")).unwrap().is_empty());
    assert!(group_set(Some("   ")).unwrap().is_empty());
}

#[test]
fn trusted_groups_authorize_conversations_without_granting_users_access() {
    use super::sessions::{Session, Sessions};
    let profile = menu_profile();
    let mut security = security(Some(ADMIN), 10);
    security.authorized_groups = group_set(Some(TRUSTED_GROUP)).unwrap();
    let send = |security: &mut Security, text: &str, user: &str, group: Option<&str>| {
        let mut incoming = message(text, Some(user), None, false);
        incoming.group_id = group.map(str::to_owned);
        security.handle(
            &incoming,
            &profile,
            None,
            &mut MockTransport::default(),
            |_, _| panic!("directory and group commands must stay local"),
        )
    };
    let record = send(
        &mut security,
        "/office reception",
        USER,
        Some(TRUSTED_GROUP),
    );
    assert!(record.text.contains("Sample Reception"));
    assert_eq!(record.destination, Destination::Group(TRUSTED_GROUP.into()));
    assert!(
        send(&mut security, "/office reception", USER, None)
            .text
            .contains("requires authorized")
    );
    assert!(
        send(&mut security, "/office reception", ADMIN, Some(OTHER_GROUP))
            .text
            .contains("directly")
    );
    assert!(
        send(&mut security, "/auth check", USER, None)
            .text
            .contains("Public")
    );
    assert!(
        send(&mut security, "/auth add", ADMIN, Some(TRUSTED_GROUP))
            .text
            .contains("directly")
    );
    assert!(
        send(
            &mut security,
            "/attachment-demo",
            ADMIN,
            Some(TRUSTED_GROUP)
        )
        .text
        .contains("directly")
    );
    let direct = send(&mut security, "/help", USER, None).text;
    assert!(!direct.contains("/authorized-info") && !direct.contains("/office <value>"));
    let admin_direct = send(&mut security, "/help", ADMIN, None).text;
    assert!(admin_direct.contains("/authorized-info") && admin_direct.contains("/office <value>"));
    assert!(!admin_direct.contains("/attachment-demo"));
    let help = send(&mut security, "/help", USER, Some(TRUSTED_GROUP)).text;
    assert!(help.contains("/office <value>"));
    assert!(!help.contains("/auth") && !help.contains("/whoami"));
    // Exercise a pending directory selection without requiring duplicate example records.
    let mut incoming = message("1", Some(USER), None, false);
    incoming.group_id = Some(TRUSTED_GROUP.into());
    let key = Sessions::key(&incoming).unwrap();
    assert!(
        security
            .sessions
            .open(key, Session::Directory(vec![0]), Instant::now())
    );
    security.authorized_groups.clear();
    let denied = send(&mut security, "1", USER, Some(TRUSTED_GROUP));
    assert!(denied.text.contains("requires authorized"));
    assert!(denied.attachments.is_empty());
    assert!(security.cooldown.recent.is_empty());
}
