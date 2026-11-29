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
- `SIGNAL_BOT_NAME`: Group activation prefix (default: `bot`, used as `!bot`).

These settings apply to development and production. Restart the bot after configuration changes.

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
    "conversational_responses": true
  }
}
```

| Field | Description |
| --- | --- |
| `version` | Schema version (currently `1`). |
| `name` | Bot display name. |
| `specialty` | Shop specialty used in help and answering instructions. |
| `features` | Optional feature switches; both default to `false`. |

### commands.json

Required when either feature is enabled. Contains an array of command definitions:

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
| `command` | Required lowercase command name, without `/`. |
| `description` | Required command description. |
| `aliases` | Optional alternative commands or phrases. |
| `kind` | Required: `quick_reference` or `conversation`. |
| `scope` | `any` (default) or `direct` (direct messages only). |
| `enabled` | Enable or disable the command (default: `true`). |
| `response_file` | Required UTF-8 text file, relative to the profile directory. |

Command types:

- `quick_reference`: Checklists, guides, and directories. Listed in `/help` when active and applicable to the conversation.
- `conversation`: Greetings, radio checks, and other conversational replies. Not listed in `/help`.

Both the command and its corresponding feature switch must be enabled.

### Response files

Create the referenced file, such as `responses/contacts.txt`:

```text
Contact your designated shop representative through approved channels.
```

Configured replies are sent directly without retrieval or LLM calls. A `direct` scope restricts conversation type, not user access; it is not authentication.

## Core Commands

Always available, independent of profile features. No LLM calls are required.

| Command | Aliases | Description |
| --- | --- | --- |
| `/help` | `menu`, `commands`, `start` | List available commands. |
| `/ping` | | Reply with `pong`. |
| `/status` | `info` | Bot identity, version, indexed document count, and Smart RAG flags. |
| `/manuals` | `manual`, `docs`, `documents` | List indexed publications. |
| `/whoami` | `myid`, `id` | Your Signal UUID and phone number, when available. Direct only. |
| `/version` | | Cargo package name and version. |
| `/about` | | Bot identity and capabilities. |

Core commands and aliases are reserved. `/status` reports local state, not external provider health. `/manuals` reads the active index, not the PDF directory. Both report unavailable information when running without an index. `/whoami` displays `Not available` for missing identity fields and is not proof of authorization. Direct-only commands are omitted from group help.

## Message Handling

Commands and aliases match exactly after normalization of case, whitespace, apostrophes, and punctuation. The leading slash is optional. Longer questions containing a command name do not automatically match it.

In groups, messages must address the bot using a native mention or its configured prefix (`!bot`). Direct messages do not require activation.

Routing order:

1. Apply group activation.
2. Match core and configured commands.
3. Respond locally to unknown slash commands and recognized disabled commands.
4. Reject unmatched messages with fewer than three whitespace-separated words.
5. Send remaining questions to RAG, preserving their text after activation is removed.

| Input (example profile) | Behavior |
| --- | --- |
| `ping` | Local response. |
| `contacts` | Configured response in direct messages. |
| `/inspection` | Unknown command. |
| `Inspection` | Request a complete question. |
| `Vehicle maintenance` | Request a complete question. |
| `Define vehicle inspection` | RAG. |
| `!bot vehicle maintenance` (group) | Request a complete question. |
| Unaddressed group message | Ignored. |

Short unmatched messages receive `Please enter a complete question or type /help for available commands.` without retrieval or an LLM call. Activation text does not count toward the minimum. Known commands and the explicit `--ask` CLI are unaffected; empty messages retain their existing handling.

## Knowledge Base

The shared `config/answering.txt` uses the active profile's specialty in Signal and CLI answering. Profiles do not automatically select or isolate knowledge databases.

Pass the correct index explicitly:

```bash
cargo run -- --socket-client /path/to/signal.sock /path/to/knowledge.db
cargo run -- --ask /path/to/knowledge.db "Your document question"
```

Keep profiles, indexes, and authorized documents aligned. `terminology.json` and `concepts.json` remain with the manuals used for ingestion. Changes to profile identity or commands do not require an index rebuild.

Only submit documents and questions authorized for the configured LLM provider.

## Validation and Security

Invalid configuration prevents startup:

- Unsupported schema versions, unknown keys, and conflicting normalized commands or aliases (including core aliases) are rejected.
- Required active files must exist and be nonempty. Disabled commands do not load response files.
- Response paths and resolved symlink targets must stay within the profile directory.

Validate operational checklists, forms, radio codes, and other static responses against current authorized publications and local policy. Include publication and page references where appropriate. Static replies do not receive automatic citation validation; keep unapproved commands disabled.

Never store credentials, personal information, or restricted operational data in profile responses. The tracked example contains fictional generic content.

## Version Control

The root `.gitignore` allows this README and `profiles/example/` to be tracked. Other shop profiles are ignored by default.

```bash
# Verify custom profile is ignored
git check-ignore profiles/my-shop/profile.json

# Remove an already tracked private profile without deleting local files
git rm -r --cached --ignore-unmatch profiles/my-shop

# Verify tracked profiles before committing
git ls-files profiles/
```

Ignoring or untracking files does not remove them from Git history. Never commit credentials or restricted information.

## Current Scope

Profiles currently support single text replies, quick references, conversational responses, dynamic help, conversation scope, and core commands. Facts, interactive menus, attachments, message feedback, authorization, and location/route directories are not yet implemented.
