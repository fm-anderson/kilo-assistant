# Changelog

## [1.1.0] - 2026-12-05

### Added

- Optional `about_file` profile configuration for customizing
  the built-in `/about` command.
- Portable production backups with consistent service shutdown,
  SHA-256 verification, and automatic service recovery.

### Changed

- Expanded deployment documentation with manual recovery
  and server migration procedures.

### Tests

- Added three tests covering custom about responses,
  backward compatibility, and response file validation.
- 171 automated tests passing.

## [1.0.0] - 2026-12-05

First stable production release of KILO Assistant
(Knowledge Interface for Local Operations).

### Features

- Native Rust implementation with no Python runtime dependency.
- Signal integration through Unix socket JSON-RPC.
- SQLite FTS5 document retrieval and contextual indexing.
- Smart RAG with bounded document research and navigation.
- Page-level source citations and supported partial answers.
- OpenAI, OpenRouter, and Groq provider support.
- Configurable primary, fallback, and research models.
- Career-field-neutral architecture with customizable profiles.
- Quick references, conversational responses, and interactive menus.
- Configurable organizational directory with attachment support.
- User authorization, trusted groups, and question cooldowns.
- Native Signal text formatting.
- Categorized help with configurable command visibility.
- Graceful shutdown and production diagnostic logging.

### Deployment

- Native ARM64 Linux support.
- Dedicated service account and protected application files.
- Hardened systemd service definitions.
- Deployment, maintenance, backup, and migration documentation.
- 168 passing automated tests.
