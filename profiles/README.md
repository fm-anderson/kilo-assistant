# Shop Profiles

Shop profiles allow the Signal Knowledge Bot to support different specialties, AFSCs, and organizations without modifying the Rust application. Each shop maintains its own identity, commands, responses, and authorized documents.

The current profile schema version is `1`.

## Getting Started

Copy the tracked example profile to a new directory:

```bash
cp -R profiles/example profiles/my-shop
```

Add the following settings to `.env`:

```dotenv
BOT_PROFILE=profiles/my-shop
SIGNAL_BOT_NAME=bot
```

| Variable          | Description                                               | Default                  |
| ----------------- | --------------------------------------------------------- | ------------------------ |
| `BOT_PROFILE`     | Path to the active shop profile directory.                | Generic built-in profile |
| `SIGNAL_BOT_NAME` | Name used in the group activation prefix, such as `!bot`. | `bot`                    |

Without `BOT_PROFILE`, the application uses its generic identity, built-in help and ping commands, and document-answering functionality.

Restart the application after modifying a profile. Configuration is loaded at startup.

## Directory Structure

```text
profiles/
├── .gitignore
├── README.md
├── example/
│   ├── profile.json
│   ├── commands.json
│   └── responses/
│       └── contacts.txt
└── my-shop/
    ├── profile.json
    ├── commands.json
    └── responses/
        └── contacts.txt
```

The `example` profile is tracked in Git and uses generic content. Custom shop profiles are ignored by default.

## Profile Configuration

Every profile requires a `profile.json` file:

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

| Field       | Description                                              |
| ----------- | -------------------------------------------------------- |
| `version`   | Configuration schema version. Currently `1`.             |
| `name`      | Bot display name used in application responses and help. |
| `specialty` | Shop specialty used in document-answering instructions.  |
| `features`  | Optional feature switches.                               |

### Feature Switches

| Feature                    | Description                                                                      | Default |
| -------------------------- | -------------------------------------------------------------------------------- | ------- |
| `quick_references`         | Enables configured quick-reference commands.                                     | `false` |
| `conversational_responses` | Enables configured greetings, liveness checks, and other conversational replies. | `false` |

When either feature is enabled, the profile must include `commands.json`.

## Configurable Commands

The `commands.json` file contains an array of command definitions.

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

| Field           | Required | Description                                                  |
| --------------- | -------- | ------------------------------------------------------------ |
| `command`       | Yes      | Lowercase canonical command name, without the leading slash. |
| `description`   | Yes      | Human-readable command description.                          |
| `kind`          | Yes      | Either `quick_reference` or `conversation`.                  |
| `aliases`       | No       | Alternative commands or phrases.                             |
| `scope`         | No       | `any` or `direct`. Defaults to `any`.                        |
| `enabled`       | No       | Whether the command is active. Defaults to `true`.           |
| `response_file` | Yes      | UTF-8 text file path relative to the profile directory.      |

### Command Types

- `quick_reference`: A deterministic response such as a checklist, reference guide, or directory. Enabled, applicable quick references appear in dynamic help.
- `conversation`: A deterministic conversational response such as a greeting, radio check, or thank-you reply. These do not appear in dynamic help.

A command is active only when both its individual `enabled` setting and its corresponding feature switch are enabled.

### Response Files

Create `responses/contacts.txt` with the desired response, for example:

```text
Contact your designated shop representative through approved channels.
```

Response files contain the text sent to the user. Matching a configured command does not invoke document retrieval or an LLM.

### Command Matching

Commands and aliases are matched exactly after normalization of case, whitespace, apostrophes, and punctuation. A leading slash is optional for registered commands.

For the example above, `/contacts`, `Contacts`, and `contact information` match the same command. A longer question containing those words does not automatically match the command.

Core help and ping commands and their aliases are reserved and cannot be overridden by a profile.

Unknown slash commands and recognized disabled commands receive local responses rather than being passed to the LLM.

### Conversation Scope

- `any`: Available in direct messages and activated group messages.
- `direct`: Available only in direct messages.

**A direct-message restriction is not authentication.** Do not use it as a substitute for authorization or store restricted directory information in response files.

### Dynamic Help

The `/help` response is generated from the active profile and built-in commands. Disabled commands and conversational replies do not appear in the quick-reference command list. Direct-only commands are excluded from group help.

## Message Routing

Signal messages are processed in the following order:

1. Apply group activation rules.
2. Match built-in and configured commands or conversational responses.
3. Handle unknown slash commands and recognized disabled commands locally.
4. Validate the minimum question length for unmatched messages.
5. Pass eligible document questions to the existing RAG pipeline.

### Group Activation

In group conversations, the bot only processes messages addressed to it through a native mention or its configured command prefix. For example, with `SIGNAL_BOT_NAME=bot`:

```text
!bot contacts
!bot What documents are available?
```

The command prefix or matching native mention is removed before routing. Direct messages do not require group activation.

### Minimum Question Length

After deterministic routing, an unmatched Signal message must contain at least **three whitespace-separated words** to invoke RAG. Shorter unmatched messages receive the following local response:

```text
Please enter a complete question or type /help for available commands.
```

This prevents accidental sends and unrecognized short commands from consuming retrieval and LLM resources. Known commands are handled before this check, regardless of length. Group activation text does not count toward the minimum. Empty messages retain their existing handling.

| Input (example profile)                                 | Behavior                                 | LLM call                      |
| ------------------------------------------------------- | ---------------------------------------- | ----------------------------- |
| `ping`                                                  | Returns `pong`.                          | No                            |
| `contacts`                                              | Configured response in a direct message. | No                            |
| `Inspection`                                            | Requests a complete question.            | No                            |
| `Vehicle maintenance`                                   | Requests a complete question.            | No                            |
| `/inspection`                                           | Unknown-command response.                | No                            |
| `Define vehicle inspection`                             | Passed to RAG.                           | Yes, if answering requires it |
| `!bot vehicle maintenance` (group)                      | Requests a complete question.            | No                            |
| `Define vehicle inspection` (unaddressed group message) | Ignored.                                 | No                            |

Eligible document questions retain their original text after group activation is removed. The explicit `--ask` CLI is unaffected by the minimum question length rule.

## Knowledge Base and Answering Instructions

The shared `config/answering.txt` uses the selected profile's specialty for both Signal document answering and `--ask`.

A profile does **not** automatically select or isolate a knowledge database. Pass the correct database explicitly when running the application:

```bash
cargo run -- --socket-client /path/to/signal.sock /path/to/knowledge.db
```

```bash
cargo run -- --ask /path/to/knowledge.db "Your document question"
```

Keep each shop's profile, knowledge index, and authorized documents aligned. Changing the profile does not change the documents available to the answering pipeline.

Existing `terminology.json` and `concepts.json` files remain with the manuals used for ingestion. Changing profile commands or identity alone does not require rebuilding the index.

Only submit documents and questions authorized for the configured LLM provider.

## Configuration Validation

The application validates profile configuration at startup. Invalid configuration prevents startup rather than silently loading incomplete commands.

- Unsupported schema versions and unknown configuration keys are rejected.
- Conflicting normalized commands or aliases, including reserved core aliases, are rejected.
- Required active configuration and response files must exist and be nonempty.
- Response paths must remain inside the profile directory, including resolved symlink targets.
- Disabled commands do not load their response files.

## Operational Content

Shop administrators are responsible for the accuracy, currency, and approval of configured responses. Static responses migrated from legacy systems must be independently validated against current authorized publications and applicable local policy.

Review operational checklists, forms, radio codes, and safety-critical procedures before enabling them. Include applicable publication and page references in response text where appropriate.

Deterministic replies are not RAG answers and do not receive automatic citation validation. Use `enabled: false` for commands that have not been approved for the intended deployment.

Do not store credentials, personal information, or restricted operational data in profile response files. The example profile contains fictional generic content only.

## Current Implementation

The current profile implementation supports single text replies, configurable quick references, conversational responses, dynamic help, and direct-message scope.

Facts lookup, interactive menus, attachments, message feedback, authorization, location and route directories, and additional system commands are not yet implemented in this milestone.

## Version Control

The `profiles/.gitignore` file allows only itself, this README, and the example profile to be tracked. Other shop profile directories are ignored by default. Existing root ignore rules remain unchanged.

Check whether your custom profile is ignored:

```bash
git check-ignore profiles/my-shop/profile.json
```

If a private profile is already tracked, remove it from the Git index without deleting local files:

```bash
git rm -r --cached --ignore-unmatch profiles/my-shop
```

Verify tracked profile files before committing:

```bash
git ls-files profiles/
```

Ignoring or untracking files does not remove them from Git history. Never commit credentials or restricted information.
