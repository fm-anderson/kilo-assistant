# Shop Profiles

KILO Assistant supports different Air Force specialties, AFSCs, and organizations through configurable shop profiles. No Rust programming is required.

## Getting Started

**1. Copy the example profile:**

```bash
cp -R profiles/example profiles/my-shop
```

**2. Customize your profile:**

- `profile.json` — Assistant identity and enabled features.
- `commands.json` — Quick references, conversational replies, and menus.
- `responses/` — Text responses.
- `directory.json` — Optional organizational directory.
- `data/` and `attachments/` — Supporting records and files.

**3. Configure `.env`:**

```dotenv
BOT_PROFILE=profiles/my-shop
SIGNAL_BOT_NAME=kilo
```

`BOT_PROFILE` selects the active profile. If omitted, KILO uses its default identity and built-in commands.

`SIGNAL_BOT_NAME` sets the group activation prefix (default: `kilo`).

**4. Start KILO with your shop's knowledge index:**

```bash
cargo run -- --socket-client /path/to/signal.sock /path/to/knowledge.db
```

Profiles do not automatically select a knowledge database. Use an index built from your shop's approved publications.

Keep `terminology.json` and `concepts.json` alongside the manuals used for ingestion.

Restart KILO after changing its configuration or profile. Profile changes do not require rebuilding the knowledge index.

## Profile Configuration

### profile.json

Define your assistant's identity and enable the features your shop needs:

```json
{
  "version": 1,
  "name": "KILO Assistant",
  "specialty": "My Shop Specialty",
  "features": {
    "quick_references": true,
    "conversational_responses": true,
    "interactive_menus": true,
    "organizational_directory": false
  }
}
```

Omitted features default to `false`.

To customize the built-in `/about` reply, optionally add a top-level
`"about_file": "responses/identity.txt"` property to `profile.json` and create
that UTF-8 text file inside the profile directory. The file must be nonempty
and is validated and loaded at startup; restart KILO after editing it.
Omit `about_file` to keep the default reply using the profile name and specialty.

`/about` remains a public built-in command, independent of optional profile
features. Only include information approved for all users who can invoke it.
A conversational identity command may use the same file as its `response_file`;
no alias for `about` is needed or allowed.

### commands.json

Define commands and their associated responses:

```json
[
  {
    "command": "contacts",
    "description": "Shop Contact Information",
    "aliases": ["contact information"],
    "kind": "quick_reference",
    "scope": "direct",
    "response_file": "responses/contacts.txt"
  }
]
```

| Field           | Description                                      |
| --------------- | ------------------------------------------------ |
| `command`       | Lowercase command name without `/`.              |
| `description`   | User-facing description.                         |
| `aliases`       | Optional alternative commands or phrases.        |
| `kind`          | `quick_reference`, `conversation`, or `menu`.    |
| `scope`         | `any` (default) or `direct`.                     |
| `access`        | `public` (default) or `authorized`.              |
| `enabled`       | Enable or disable the command (default: `true`). |
| `show_in_help`  | Optional visibility override; defaults to true for quick references and menus, false for conversations. |
| `help_category` | Optional heading (default: `Commands`). |
| `response_file` | Path to a text response.                         |
| `options`       | Interactive menu options.                        |
| `parts`         | Multipart responses; replaces `response_file`.   |

Command names and aliases must be unique and cannot conflict with built-in or directory commands.

Commands and their corresponding features must both be enabled. By default, quick references and menus appear in `/help`; conversational replies do not. Use `show_in_help: false` to hide a command without disabling it, or `true` to explicitly advertise a conversational reply. `help_category` groups visible canonical commands; categories and commands retain first appearance order. Live help respects conversation scope and authorization; aliases are not listed.

Directory-only profiles do not require `commands.json`.

### Response Files

Create the referenced file, for example `responses/contacts.txt`:

```text
**Shop Contact Information**

Contact your designated shop representative through approved channels.
```

Configured replies are sent directly without using an AI model.

#### Text Formatting

| Syntax                 | Signal appearance |
| ---------------------- | ----------------- |
| `**text**`             | Bold              |
| `*text*`               | Italic            |
| `~text~` or `~~text~~` | Strikethrough     |
| `` `text` ``           | Monospace         |

For example:

```text
**Quick Reference**
*Publication Reference*

• **Step 1:** Review the applicable publication.
• **Step 2:** Confirm the required procedure.
```

Formatting applies to all outgoing Signal messages.

Keep paired markers on the same line without spaces immediately inside them. Nested formatting and full Markdown are not supported. Use a backslash to escape literal markers, such as `\*text\*`. Unmatched markers remain visible.

### Attachments and Multipart Replies

Use `parts` instead of `response_file` to send multiple messages or attachments:

```json
{
  "command": "reference",
  "description": "Shop Reference Guide",
  "kind": "quick_reference",
  "parts": [
    { "response_file": "responses/reference.txt" },
    { "attachments": ["attachments/reference.png"] }
  ]
}
```

Each part can contain text, attachments, or both. Parts are sent in order.

Limits:

- 10 parts per command.
- 4 attachments per part.
- 10 MiB per nonempty attachment.

All paths must be relative to the profile directory. The Signal daemon must have permission to read attachments.

If a send fails, remaining parts are not sent. Previously accepted messages are not replayed.

Incoming attachments are not processed by KILO. Use signal-cli's `--ignore-attachments` daemon option, if supported by your installed version, to prevent unnecessary incoming file downloads.

### Interactive Menus

Enable `interactive_menus` and define a menu:

```json
{
  "command": "shopmenu",
  "description": "Shop Quick Reference",
  "kind": "menu",
  "options": [
    {
      "label": "Contact Information",
      "command": "contacts"
    }
  ]
}
```

Options reference enabled quick references, including multipart replies.

Users select an option by number or label. Menus expire after five minutes. Use `/cancel` to close a menu or enter another recognized command to replace it.

Access and conversation restrictions apply to both the menu and selected command.

## Using KILO

Send commands or document questions directly to KILO.

In groups, use a native mention or the configured prefix:

```text
!kilo ping
!kilo What are the vehicle inspection requirements?
```

Group activation also applies to menu selections, such as `!kilo 1`.

Commands are case-insensitive, and the leading slash is optional. Unrecognized document questions must contain at least three words.

### Built-in Commands

| Command    | Description                                                     |
| ---------- | --------------------------------------------------------------- |
| `/help`    | Available commands.                                             |
| `/ping`    | Connectivity check.                                             |
| `/status`  | Identity, version, document count, and Smart RAG settings.      |
| `/manuals` | Indexed publications.                                           |
| `/whoami`  | Your Signal UUID and phone number, when available. Direct only. |
| `/version` | Application version.                                            |
| `/about`   | Assistant identity and capabilities.                            |
| `/cancel`  | Cancel the current selection.                                   |

Document questions show a searching reaction and typing indicator while processing. Attachment replies show typing during delivery. Feedback is cleared when processing finishes, provided the connection remains available.

To test document answers from the terminal:

```bash
cargo run -- --ask knowledge.db "Your document question"
```

## Organizational Directory

The optional directory provides controlled access to organizational information, such as offices, buildings, contacts, categories, map links, and photographs.

Directory lookups are handled locally without document ingestion or AI model calls.

Enable `organizational_directory` in `profile.json` and create `directory.json` in the profile root.

### Example Configuration

```json
{
  "data_file": "data/offices.json",
  "id_field": "office_id",
  "record_label": "Office",
  "name_field": "title",
  "group_field": "category",
  "group_label": "Category",
  "display_fields": [
    { "field": "telephone", "label": "Phone", "phone": true },
    { "field": "hours", "label": "Hours" }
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

Create the corresponding `data/offices.json`:

```json
[
  {
    "office_id": "reception",
    "title": "Sample Reception",
    "category": "services",
    "telephone": "2025550105",
    "hours": "Weekdays"
  }
]
```

Example commands:

| Command                   | Result                      |
| ------------------------- | --------------------------- |
| `/office reception`       | Office details.             |
| `/category services`      | Offices in a category.      |
| `/categories`             | Available categories.       |
| `offices by category`     | Grouped directory listing.  |
| `/category-for reception` | Office category.            |
| `/offices`                | Complete directory listing. |

Repeated IDs produce an interactive selection menu. Directory access is required for both lookups and selections.

### Directory Configuration Reference

| Field                        | Purpose                                                          |
| ---------------------------- | ---------------------------------------------------------------- |
| `show_in_help`              | Optional; defaults to true. Set false when a separate guide covers directory commands. |
| `data_file`                  | Required JSON array of records.                                  |
| `id_field`                   | Required record identifier.                                      |
| `record_label`               | Required display label, such as Office or Building.              |
| `name_field`                 | Optional record name.                                            |
| `description_field`          | Optional record description.                                     |
| `display_fields`             | Ordered fields displayed in responses.                           |
| `group_field`, `group_label` | Optional record grouping. Required together for group commands.  |
| `coordinates_field`          | Optional coordinates for map links.                              |
| `map_providers`              | Optional map providers.                                          |
| `attachments_dir`            | Optional attachment directory.                                   |
| `attachment_fields`          | Up to four fields containing attachment filenames.               |
| `numeric_ids`                | Require numeric identifiers.                                     |
| `numeric_groups`             | Require numeric group identifiers.                               |
| `bare_numeric_lookup`        | Allow numeric lookups without a command; requires `numeric_ids`. |
| `messages`                   | Optional response overrides.                                     |
| `commands`                   | Directory command patterns.                                      |

Display fields support optional `label`, `aliases` for alternative JSON keys, and `phone` for telephone formatting. Omit the label to display an unlabeled note.

Lookup, group, and reverse commands require one `{value}` placeholder. Other directory commands use exact phrases. When directory help is enabled, the first pattern in each list appears in help for authorized users.

For numeric identifiers, compact aliases such as `b{value}` are supported. Active menu selections take precedence over bare numeric lookups.

Directory data and attachments must remain inside the profile. Missing optional values and images are omitted. Unsafe paths, escaping symlinks, and oversized attachments are rejected.

Directory limits: 10 MiB JSON, 10,000 records, 20 selection options, and 10 MiB per attachment.

### Map Links

Configure map providers in your preferred order:

```json
"coordinates_field": "coordinates",
"map_providers": ["apple", "google", "waze"]
```

Coordinates use `latitude, longitude` format.

Apple and Google provide satellite map links; Waze provides navigation links. Omit `map_providers` or use an empty array to disable maps.

No API credentials are required. Opening a map link may share coordinates with the selected provider.

### Custom Directory Messages

Override only the messages you want to customize:

```json
"messages": {
  "missing_identifier": "Enter an office identifier.",
  "record_not_found": "No office matches {query}.",
  "multiple_matches": "Choose from {count} entries for {id}.",
  "selection_instructions": "Reply with a number or /cancel."
}
```

All messages support `{record_label}`, `{record_label_lower}`, and `{group_label}`.

| Message keys                                                                                                       | Additional placeholders           |
| ------------------------------------------------------------------------------------------------------------------ | --------------------------------- |
| `missing_identifier`, `record_not_found`, `reverse_not_found`, `groups_not_found`                                  | `{query}`                         |
| `too_many_matches`                                                                                                 | `{query}`, `{count}`              |
| `multiple_matches`                                                                                                 | `{id}`, `{query}`, `{count}`      |
| `reverse_heading`                                                                                                  | `{id}`, `{query}`                 |
| `group_heading`                                                                                                    | `{group}`                         |
| `group_count`, `group_entry_count`                                                                                 | `{group}`, `{count}`, `{entries}` |
| `selection_instructions`, `invalid_selection`, `not_assigned`, `groups_heading`, `list_heading`, `empty_directory` | None                              |

Omitted messages retain their defaults. Unknown keys and unsupported placeholders are rejected at startup. Authorization errors are system messages and cannot be customized here.

The example profile includes fictional directory records, quick references, menus, and attachments. Use it as a starting point for your own deployment.

## Authorization and Access

Configure administrators, trusted groups, and rate limits in `.env`:

```dotenv
SIGNAL_ADMIN_NUMBERS=+15550000001
SIGNAL_AUTHORIZED_GROUPS=
SIGNAL_QUESTION_COOLDOWN_SECS=10
BOT_STATE_DB=bot.db
```

| Setting                         | Description                                                                                                      |
| ------------------------------- | ---------------------------------------------------------------------------------------------------------------- |
| `SIGNAL_ADMIN_NUMBERS`          | Comma-separated international phone numbers or Signal UUIDs. Omit to disable administration; do not leave empty. |
| `SIGNAL_AUTHORIZED_GROUPS`      | Comma-separated exact Signal group IDs. Omit or leave empty to disable trusted groups.                           |
| `SIGNAL_QUESTION_COOLDOWN_SECS` | Seconds between document questions per user. Default: 10; range: 0–3600; 0 disables.                             |
| `BOT_STATE_DB`                  | Persistent authorization database. Default: `bot.db`.                                                            |

Administrator UUIDs are preferable for long-term use because phone numbers can be reassigned.

### Command Permissions

| Configuration                         | Access                                                                 |
| ------------------------------------- | ---------------------------------------------------------------------- |
| `scope: any`, `access: public`        | Direct messages and addressed group messages.                          |
| `scope: direct`, `access: public`     | Direct messages only.                                                  |
| `scope: any`, `access: authorized`    | Authorized individuals in private chats and members of trusted groups. |
| `scope: direct`, `access: authorized` | Authorized individuals in private chats only.                          |

Administrators are implicitly authorized in private chats. Directory records always require authorization.

Document questions remain public, subject to group activation and rate limits.

### Managing Authorized Users

All authorization commands are direct-message only.

| Command                            | Access         |
| ---------------------------------- | -------------- |
| `/auth check`                      | Everyone       |
| `/auth`                            | Administrators |
| `/auth list [page]`                | Administrators |
| `/auth add <phone or UUID> [name]` | Administrators |
| `/auth remove <phone or UUID>`     | Administrators |

Example:

```text
/auth add +15550000002 John Doe
/auth list
/auth remove +15550000002
```

Phone numbers must include the country code. KILO resolves them to Signal UUIDs automatically. If resolution fails, ask the user to send `/whoami` and authorize their UUID.

New users receive a welcome message. Updating existing users does not resend it. Authorization remains active if welcome delivery fails.

Administrators are managed through `.env`, not through `/auth`.

### Trusted Groups

Obtain the exact, case-sensitive group IDs from your Signal daemon and add them to `SIGNAL_AUTHORIZED_GROUPS`. Group names are not accepted.

Trusted groups allow authorized features within that conversation. They do not grant private-chat access or administrator privileges to individual members.

Unlisted groups cannot access restricted features, even when the sender is an authorized user or administrator.

All group members can see replies, including members added after the group was trusted. Approve the entire audience and review membership regularly.

Group activation, direct-only restrictions, and session access checks remain in effect.

### Question Cooldown

The cooldown applies across private and group conversations and starts after an answer attempt finishes.

Administrators and local commands are exempt. Rejected questions do not extend the cooldown. Document questions are limited to 8 KiB.

## Security and Backups

- Use only publications and questions approved for the configured AI provider.
- Verify static replies against current publications and local procedures.
- Keep restricted directory information out of document questions and indexed manuals.
- Keep credentials, private profiles, databases, and operational records out of Git.
- Use a separate knowledge index and authorization database for each deployment.
- Back up `bot.db` and your private profile before upgrades.
- Restrict profile write access to trusted administrators.
- Use a trusted, single-account Signal daemon. Daemon logs may contain message contents and personal identifiers.

Custom profiles are ignored by Git by default. Only the example profile and this README are tracked. Ensure custom database paths are also ignored.

**Mission knowledge. On demand.**
