# Shop Profiles

Shop profiles customize the Signal Knowledge Bot for different specialties, AFSCs, and organizations without changing the Rust code.

## Getting Started

Copy the example profile:

```bash
cp -R profiles/example profiles/my-shop
```

Add to `.env`:

```dotenv
BOT_PROFILE=profiles/my-shop
SIGNAL_BOT_NAME=bot
```

- `BOT_PROFILE`: Active profile directory. If omitted, the bot uses its generic identity and built-in commands.
- `SIGNAL_BOT_NAME`: Group activation prefix (default: `bot`).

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

Required when any feature is enabled.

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

A `direct` scope limits a command to direct messages. Use `"access": "authorized"` to restrict it to authorized users and administrators.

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

Options reference enabled quick references by their command names. Users reply with a number or option label. Menus expire after five minutes; `/cancel` closes the current menu. A new command replaces it. Group selections must address the bot, for example `!bot 1`. Access and conversation restrictions apply to the menu and selected command.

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
!bot ping
!bot What are the vehicle inspection requirements?
```

Commands are case-insensitive and the leading slash is optional. Unrecognized questions must contain at least three words.

## Authorization and Rate Limits

Optional `.env` settings:

```dotenv
SIGNAL_ADMIN_NUMBERS=+15550000001
SIGNAL_QUESTION_COOLDOWN_SECS=10
BOT_STATE_DB=bot.db
```

| Setting | Default | Description |
| --- | --- | --- |
| `SIGNAL_ADMIN_NUMBERS` | Unset | Comma-separated international phone numbers or Signal UUIDs. Omit to disable administration; do not leave empty. |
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

Document questions and core commands remain public, subject to conversation restrictions. Profile commands can require authorization.

### Question Cooldown

The cooldown applies across direct and group conversations and begins after an answer attempt finishes. Administrators and local commands are exempt. Rejected questions do not extend the cooldown. Document questions are limited to 8 KiB.

## Message Feedback

Document questions show a searching reaction and typing indicator while the bot works. A check mark indicates that the reply was accepted by Signal, not that its content has been independently verified. Local commands and cooldown notices do not show progress feedback.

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
