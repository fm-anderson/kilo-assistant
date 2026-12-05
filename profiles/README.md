# Shop Profiles

Shop profiles customize the KILO Assistant for different specialties, AFSCs, and organizations without changing the Rust code.

## Getting Started

Copy the example profile:

```bash
cp -R profiles/example profiles/my-shop
```

Add to `.env`:

```dotenv
BOT_PROFILE=profiles/my-shop
SIGNAL_BOT_NAME=kilo
```

- `BOT_PROFILE`: Active profile directory. If omitted, the bot uses the default KILO Assistant identity and built-in commands.
- `SIGNAL_BOT_NAME`: Group activation prefix (default: `kilo`).

Restart the bot after changing its configuration or profile.

## Profile Structure

```text
profiles/my-shop/
├── profile.json
├── commands.json
└── responses/
    └── contacts.txt
```

### profile.json

```json
{
  "version": 1,
  "name": "My Shop Assistant",
  "specialty": "My Shop Specialty",
  "features": {
    "quick_references": true,
    "conversational_responses": true,
    "interactive_menus": true
  }
}
```

Set the bot's name and specialty, and enable the desired features. Feature switches default to `false` when omitted.

### commands.json

Required when quick references, conversational responses, or interactive menus are enabled. Directory-only profiles do not need this file.

```json
[
  {
    "command": "contacts",
    "description": "Shop contact instructions",
    "aliases": ["contact information"],
    "kind": "quick_reference",
    "scope": "direct",
    "enabled": true,
    "response_file": "responses/contacts.txt"
  }
]
```

| Field | Description |
| --- | --- |
| `command` | Lowercase command name without `/`. |
| `description` | Command description. |
| `aliases` | Optional alternative commands or phrases. |
| `kind` | `quick_reference`, `conversation`, or `menu`. |
| `scope` | `any` (default) or `direct`. |
| `enabled` | Whether the command is enabled (default: `true`). |
| `response_file` | Text file relative to the profile directory (quick references and conversational replies). |
| `access` | `public` (default) or `authorized`. |
| `options` | Menu options (see below). |
| `parts` | Ordered text and attachment replies (quick references only; replaces `response_file`). |

Quick references and menus appear in `/help`. Conversational responses do not. Both the command and its corresponding feature must be enabled.

Command names and aliases must be unique and cannot conflict with built-in commands.

### Response Files

Create the referenced text file, such as `responses/contacts.txt`:

```text
Contact your designated shop representative through approved channels.
```

Configured responses are sent without using the LLM. Review static responses against current authorized publications and local policy before enabling them.

A `direct` scope always limits a command to direct messages. Use `"access": "authorized"` for individually authorized users and administrators in private chats. With `"scope": "any"`, the same command is also available in explicitly authorized groups.

### Multipart Replies and Attachments

For a quick reference that sends several messages, use `parts` instead of `response_file`:

```json
{
  "command": "attachment-demo",
  "description": "Example multipart reply",
  "kind": "quick_reference",
  "scope": "direct",
  "access": "authorized",
  "parts": [
    {"response_file": "responses/attachment-intro.txt"},
    {"response_file": "responses/attachment-caption.txt", "attachments": ["attachments/sample.txt"]},
    {"attachments": ["attachments/sample.png"]}
  ]
}
```

Each part must contain text, one or more files, or both. Limits: 10 parts per command, 4 attachments per part, 10 MiB per nonempty file. Paths are relative to the profile and validated at startup. Keep profile files and directories writable only by trusted administrators; the Signal daemon must be able to read the files at send time. Restart after changes. Menu options can reference multipart quick references; the same access and scope checks apply.

Parts are sent in order, each awaiting acknowledgment. A failed send stops the remaining parts; already accepted messages are not replayed. Incoming attachments (including messages with captions) receive a text-only reminder after group activation. Their contents are not read or sent to the LLM by the Rust bot. Signal itself may download incoming files; use the daemon's `--ignore-attachments` option if supported and verified with your installed version.

### Interactive Menus

Enable `interactive_menus` and add a command like this to `commands.json`:

```json
{
  "command": "shopmenu",
  "description": "Shop menu",
  "kind": "menu",
  "scope": "direct",
  "options": [
    { "label": "Contact instructions", "command": "contacts" }
  ]
}
```

Options reference enabled quick references by their command names. Users reply with a number or option label. Menus expire after five minutes; `/cancel` closes the current menu. A new command replaces it. Group selections must address the bot, for example `!kilo 1`. Access and conversation restrictions apply to the menu and selected command.

## Core Commands

| Command | Description |
| --- | --- |
| `/help` | List available commands. |
| `/ping` | Check whether the bot is responding. |
| `/status` | Display bot identity, version, indexed document count, and Smart RAG settings. |
| `/manuals` | List indexed publications. |
| `/whoami` | Display your Signal UUID and phone number, when available. Direct only. |
| `/version` | Display application version. |
| `/about` | Display bot identity and capabilities. |

## Using the Bot

Send commands or document questions directly to the bot. In groups, use a native mention or the configured prefix:

```text
!kilo ping
!kilo What are the vehicle inspection requirements?
```

Commands are case-insensitive and the leading slash is optional. Unrecognized questions must contain at least three words.

## Organizational Directory

Optional deterministic directory lookups work with existing JSON files; no document ingestion or LLM calls are involved. Every directory lookup and selection requires either individual authorization in a direct Signal chat or an explicitly authorized Signal group. Other groups cannot access directory records, even when the sender is an administrator.

Enable the feature in the existing `profile.json` (preserve the other features):

```json
"organizational_directory": true
```

Place `directory.json` in the profile root. The following minimal example maps a JSON array of office records:

```json
{
  "data_file": "data/offices.json",
  "id_field": "office_id",
  "record_label": "Office",
  "name_field": "title",
  "group_field": "category",
  "group_label": "Category",
  "map_providers": [],
  "messages": {"record_not_found": "No office matches {query}."},
  "display_fields": [
    {"field": "telephone", "label": "Phone", "phone": true},
    {"field": "hours", "label": "Hours"}
  ],
  "commands": {
    "lookup": ["office {value}"],
    "group": ["category {value}"],
    "groups": ["categories"],
    "grouped": ["offices by category"],
    "reverse": ["category-for {value}"],
    "list": ["offices"]
  }
}
```

A data record could be `{"office_id":"reception","title":"Sample Reception","category":"services","telephone":"2025550105","hours":"Weekdays"}`. Field names in the mapping refer to the existing JSON keys. IDs may be strings or numbers; repeated IDs produce a selection menu. The directory uses the same five-minute per-user/per-conversation session store as configured menus. A recognized new command replaces the session; `/cancel` closes it. Access is checked again when selecting an entry. Invalid selections remain local until a valid selection, cancellation or expiry.

| Mapping | Purpose |
| --- | --- |
| `data_file`, `id_field`, `record_label` | Required record source, identifier and display label. |
| `name_field`, `description_field` | Optional names and descriptions for menus and lists. |
| `display_fields` | Ordered fields; optional `label`, `aliases` (alternate JSON keys), and `phone` formatting. Omit the label for an unlabeled note. |
| `group_field`, `group_label` | Optional grouping; provide both if using group commands. |
| `coordinates_field` | Optional `latitude, longitude` field for map links. |
| `map_providers` | Ordered list of `apple`, `google`, `waze`. Omit or use `[]` to disable links. Enabled providers require `coordinates_field`. |
| `messages` | Optional directory response overrides; see below. |
| `attachments_dir`, `attachment_fields` | Optional directory and up to four filename fields. |
| `numeric_ids`, `numeric_groups` | Require numeric command arguments when enabled; permit compact numeric aliases. |
| `bare_numeric_lookup` | Optional numeric ID lookup without a command; requires `numeric_ids`. Active menu selections take precedence. |
| `commands` | Required `lookup` patterns; optional group lookup, group overview, grouped listing, reverse lookup and full listing. |

Commands match case-insensitively with an optional leading slash. Lookup, group and reverse patterns contain one `{value}` placeholder; other commands are exact phrases. The first pattern in each list is shown in help. Examples of compact numeric patterns: `b {value}`, `b{value}`. Add explicit natural-language templates when needed; arbitrary paraphrases are not interpreted by the directory. Use configured directory commands for private lookups rather than submitting sensitive information as document questions.

Data and attachments must reside inside the active profile. Missing optional values (`null`, `N/A`, `NONE`, `NULL`, empty strings) are omitted. Missing optional images are skipped; unsafe paths, escaping symlinks and oversized attachments fail startup. Images are deduplicated by resolved path; numeric filename suffix variations such as `_01.jpg` and `-01.jpg` are supported. Attachments use the existing 10 MiB limit. Directory JSON is limited to 10 MiB and 10,000 records; selection menus are limited to 20 entries. Restart the bot after changing directory data or mappings.

### Map Links and Messages

To enable maps, set `coordinates_field` to your existing coordinate key and choose the providers in the desired order:

```json
"coordinates_field": "coordinates",
"map_providers": ["apple", "google", "waze"]
```

Apple and Google use satellite map links; Waze uses a navigation link. Invalid or missing coordinates produce no links. No map API calls or credentials are required. Opening a link may share the coordinates with the chosen provider.

Override only the directory messages you want to change:

```json
"messages": {
  "missing_identifier": "Enter an office identifier.",
  "record_not_found": "No office matches {query}.",
  "multiple_matches": "Choose from {count} entries for {id}.",
  "selection_instructions": "Reply with a number or office name, or /cancel."
}
```

All messages support `{record_label}`, `{record_label_lower}`, and `{group_label}`. Additional placeholders depend on the message:

| Message keys | Additional placeholders |
| --- | --- |
| `missing_identifier`, `record_not_found`, `reverse_not_found`, `groups_not_found` | `{query}` |
| `too_many_matches` | `{query}`, `{count}` |
| `multiple_matches` | `{id}`, `{query}`, `{count}` |
| `reverse_heading` | `{id}`, `{query}` |
| `group_heading` | `{group}` |
| `group_count`, `group_entry_count` | `{group}`, `{count}`, `{entries}` |
| `selection_instructions`, `invalid_selection`, `not_assigned`, `groups_heading`, `list_heading`, `empty_directory` | None |

Unknown keys or unsupported placeholders fail startup. Omitted messages keep their defaults. Authorization and session-capacity errors are system messages and are not configurable here.

### Try the Example

The single `profiles/example` profile includes fictional office records, existing quick references, menus, and attachment examples. With an authorized test account, try `/office reception`, `/offices`, `/category services`, and `/categories`. Copy the example to your own private profile and replace its records and mappings with approved information. Keep directory data and images out of Git and out of the indexed manuals.

## Authorization and Rate Limits

Optional `.env` settings:

```dotenv
SIGNAL_ADMIN_NUMBERS=+15550000001
# SIGNAL_AUTHORIZED_GROUPS=your-signal-group-id
SIGNAL_QUESTION_COOLDOWN_SECS=10
BOT_STATE_DB=bot.db
```

| Setting | Default | Description |
| --- | --- | --- |
| `SIGNAL_ADMIN_NUMBERS` | Unset | Comma-separated international phone numbers or Signal UUIDs. Omit to disable administration; do not leave empty. |
| `SIGNAL_AUTHORIZED_GROUPS` | Unset | Comma-separated, case-sensitive Signal group IDs. Omit to disable trusted group access; do not leave empty. |
| `SIGNAL_QUESTION_COOLDOWN_SECS` | `10` | Seconds between document questions per user (0–3600; 0 disables cooldown). |
| `BOT_STATE_DB` | `bot.db` | Persistent authorization database. |

### Managing Users

Authorization commands are available only in direct messages.

| Command | Access | Description |
| --- | --- | --- |
| `/auth check` | Everyone | Check your access level. |
| `/auth` | Admin | Show management commands. |
| `/auth list [page]` | Admin | List administrators and authorized users. |
| `/auth add <phone or UUID> [name]` | Admin | Add or update an authorized user. |
| `/auth remove <phone or UUID>` | Admin | Revoke authorization. |

For example:

```text
/auth add +15550000002 John Doe
/auth list
/auth remove +15550000002
```

Phone numbers must include the country code. The bot resolves them to Signal UUIDs automatically. If resolution fails, ask the user to send `/whoami` and authorize their UUID instead.

New authorized users receive a welcome message. Updating an existing user does not send another welcome. Authorization remains active if the welcome message fails.

Administrators are configured in `.env`, not through authorization commands. Explicit administrator UUIDs are preferable for long-term use because phone numbers can be reassigned.

### Authorized Groups

Copy the exact group IDs from your Signal daemon (not the group names) into `SIGNAL_AUTHORIZED_GROUPS`, separated by commas. Restart the bot to apply changes. The allowlist is local configuration; it does not modify Signal group membership or individual authorization grants.

| Conversation | Authorized features |
| --- | --- |
| Direct message | Individual authorization required. |
| Listed group | Available to members within that group, except explicitly direct-only commands. |
| Other group | Denied, even to individually authorized users and administrators. |

Group members do not gain private-chat authorization, administrator privileges, or cooldown exemptions. All group members can see replies, including people added to a group after it is trusted. Approve the entire group audience before enabling it, and review group membership regularly. `/auth` and `/whoami` remain direct-only. Group activation still applies to commands and selections. Menus and directory selections are isolated by sender and conversation; access is rechecked on selection.

Document questions and public profile commands remain public, subject to conversation restrictions.

### Question Cooldown

The cooldown applies across direct and group conversations and begins after an answer attempt finishes. Administrators and local commands are exempt. Rejected questions do not extend the cooldown. Document questions are limited to 8 KiB.

## Message Feedback

Document questions show a searching reaction and typing indicator while the bot works. The searching reaction is removed after the reply attempt, regardless of the answer outcome, when the connection remains available. Replies containing attachments show typing while sending. Text-only local commands and cooldown notices do not show progress feedback.

## Knowledge Base

Select the correct knowledge index when starting the bot:

```bash
cargo run -- --socket-client /path/to/signal.sock /path/to/knowledge.db
```

To ask a question from the terminal:

```bash
cargo run -- --ask /path/to/knowledge.db "Your document question"
```

Profiles do not automatically select a knowledge database. Use the appropriate index for your shop. Keep `terminology.json` and `concepts.json` with the manuals used for ingestion.

Profile changes do not require rebuilding the index.

## Security and Backups

- Only use documents and questions authorized for the configured LLM provider.
- Keep `.env`, private profiles, knowledge indexes, and authorization databases out of version control.
- Keep `bot.db` private and back it up before upgrades. Use a separate state database for each deployment.
- Do not store credentials, personal information, or restricted operational data in profile responses.
- Use a trusted, single-account Signal daemon. Daemon logs may contain message contents and personal identifiers.

Custom profiles are ignored by Git by default. Only the example profile and this README are tracked. Verify custom database paths are ignored as well.
