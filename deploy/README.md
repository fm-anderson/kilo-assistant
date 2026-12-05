# Deploy KILO Assistant

This guide covers a single-instance Linux deployment using systemd and a single-account signal-cli daemon. The installation procedure has been exercised on Debian 13, ARM64, with signal-cli 0.14.8 and systemd 257. Service definitions have passed static validation on that host.

## 1. Before installation

Obtain authorization for the hosting environment, Signal, the selected AI provider, publications, local references, and intended audience. Document questions and public commands are not restricted by the directory allowlist. Do not send restricted material to a commercial provider merely because an API key is available. Static replies and directory records require approval too. Review group membership and provider spending controls.

Install Git, a C compiler, make, curl, CA certificates, and a compatible signal-cli release following its installation instructions. The templates assume `/usr/local/bin/signal-cli`. Verify that your installed version supports the daemon and privacy options:

```sh
command -v signal-cli
signal-cli --version
signal-cli --help
signal-cli daemon --help
```

Install a stable Rust toolchain under your normal build account, not the service account, using the instructions at https://rustup.rs/. Source `$HOME/.cargo/env` if needed.

## 2. Build and install

Clone the repository and select the reviewed revision. Do not deploy an unreviewed revision just because it is newer.

```sh
git clone https://github.com/fm-anderson/kilo-assistant.git
cd kilo-assistant
git log -1 --oneline
cargo build --release --locked
cargo test --quiet --locked
```

For a fresh installation, create the dedicated account and directories (skip account creation if already present, after checking its identity):

```sh
sudo useradd --system --user-group --no-create-home \
  --home-dir /opt/kilo --shell /usr/sbin/nologin kilo
sudo install -d -o root -g kilo -m 0750 /opt/kilo
sudo install -d -o kilo -g kilo -m 0700 /var/lib/kilo /var/lib/kilo-signal
sudo install -o root -g kilo -m 0750 target/release/kilo-assistant /opt/kilo/kilo-assistant
sudo cp -R config profiles /opt/kilo/
sudo chown -R root:kilo /opt/kilo/config /opt/kilo/profiles
sudo find /opt/kilo/config /opt/kilo/profiles -type d -exec chmod 0750 {} +
sudo find /opt/kilo/config /opt/kilo/profiles -type f -exec chmod 0640 {} +
sudo install -o root -g kilo -m 0640 .env.example /opt/kilo/.env
```

The last command is for a fresh installation only; never overwrite a live `.env` during upgrades. Keep private files out of Git. Use trusted, local sources for profiles and attachments; do not copy untrusted symlinks.

## 3. Configure your shop

Follow the [shop profile guide](../profiles/README.md). Prepare the private profile and approved manuals on a trusted machine. Install them under `/opt/kilo/profiles/<shop>` and `/opt/kilo/manuals`, respectively, with root ownership, group `kilo`, directories mode `0750`, files mode `0640`. Edit the installed environment locally with `sudoedit /opt/kilo/.env`:

```dotenv
BOT_PROFILE=profiles/my-shop
BOT_STATE_DB=/var/lib/kilo/bot.db
```

Choose one supported provider (OpenAI, OpenRouter or Groq), supply its key and supported model identifiers, and configure optional authorization settings. Replace any example values. If specifying `SIGNAL_ACCOUNT`, use the actual registered account, not a sample number. Never paste credentials into issue reports or shell commands. Verify that approved material is suitable for that specific provider.

### Knowledge index

An existing compatible KILO index can be transferred without re-ingestion. Stop any writer before copying the database or use a consistent SQLite backup. Include the source manuals and their terminology/concept files for future updates. Do not copy an incomplete staging database. For a new index, run from the source checkout with your approved provider credentials configured in a private `.env`:

```sh
cargo run --release --locked -- ingest --help
cargo run --release --locked -- ingest manuals knowledge.db --provider openai --model YOUR_APPROVED_MODEL
```

Replace provider and model as appropriate. Ingestion may incur charges and send document excerpts to the provider. Use an approved provider for ingestion as well as answering. Install a completed index:

```sh
sudo install -o root -g kilo -m 0640 knowledge.db /opt/kilo/knowledge.db
```

A new authorization database is created at startup. If transferring a previous KILO authorization database, review grants first and copy it consistently while its writer is stopped; install with owner `kilo:kilo` and mode `0600`. Do not assume a legacy application's database is compatible.

## 4. Signal account

For a fresh installation, register or link exactly one approved Signal account using the installed version's instructions. Run registration commands under the service account with `--config /var/lib/kilo-signal` (for example, `sudo -u kilo /usr/local/bin/signal-cli --config /var/lib/kilo-signal listAccounts` to inspect registered accounts). Do not register an existing production number again merely to migrate it. See migration below instead.

The daemon owns the runtime directory `/run/kilo` (mode `0700`); the account and directory permissions restrict access to the local JSON-RPC interface. Do not open a TCP or HTTP listener. The runtime directory is recreated by systemd and does not need backing up.

## 5. Install service definitions

From the repository:

```sh
sudo install -m 0644 deploy/systemd/kilo.service deploy/systemd/kilo-signal.service /etc/systemd/system/
sudo systemd-analyze verify /etc/systemd/system/kilo.service /etc/systemd/system/kilo-signal.service
sudo systemctl daemon-reload
```

Do not start these units alongside an existing daemon using the same registered account. For a fresh installation, after configuration, knowledge and account preparation:

```sh
sudo systemctl start kilo.service
sudo systemctl status kilo.service kilo-signal.service --no-pager
sudo journalctl -u kilo.service -n 50 --no-pager
```

KILO starts the Signal service through its dependency. It can reconnect if the daemon becomes unavailable. Both services run unprivileged, with protected application files. The Signal service suppresses received message stdout and scrubs logs; this is not a guarantee that all stderr is free of sensitive information.

After acceptance testing succeeds, enable both services at boot:

```sh
sudo systemctl enable kilo.service kilo-signal.service
```

## 6. Acceptance checklist

- Verify the deployed revision, profile, index, selected provider and model roles.
- Confirm `ping`, `/help`, an approved quick reference, and a known document question with accurate citations.
- Test authorized and unauthorized direct messages and groups, including directory and attachment commands where enabled.
- Verify feedback cleanup, native formatting, menu selection, and message delivery.
- Verify protected socket and database permissions with `sudo ls -ld /run/kilo /var/lib/kilo /var/lib/kilo-signal` and `sudo ls -l /run/kilo/signal.sock /var/lib/kilo/bot.db`.
- Verify `sudo systemctl stop kilo.service` (SIGTERM) while idle and during an active request; confirm clean exit and successful reply where possible. Restart afterward.
- Restart the new Signal daemon and confirm KILO reconnects. Do not do this to an unrelated production daemon.
- Inspect logs for sensitive data, unexpected failures and provider diagnostics. Measure CPU and memory while idle and during research using `systemctl status` or `systemd-cgtop`.
- Verify startup after reboot during an approved maintenance window.

A stop allows the active request to finish, but systemd may forcibly terminate it after 120 seconds. Slow multipart replies can exceed that window. Queued requests are not replayed. The service is not a durable message queue.

## 7. Operation and troubleshooting

```sh
sudo systemctl status kilo.service kilo-signal.service --no-pager
sudo journalctl -u kilo.service -n 100 --no-pager
sudo journalctl -u kilo.service -f
sudo journalctl -u kilo-signal.service -n 100 --no-pager
sudo systemctl restart kilo.service
```

Record the deployed commit, provider/model, time, error status, stage, and reproduction steps for bug reports. Share only approved, sanitized logs; daemon output, account identifiers and local paths may be sensitive. Use a sanitized reproduction question rather than collecting user conversations. Review journal access and retention according to local policy. Restart KILO after changing configuration, profiles or the published knowledge index.

## 8. Updates and backups

Build and test the reviewed revision before stopping production. Back up the current executable and compatible configuration. Stop KILO before replacing the executable or changing its state database. Install the new binary with the ownership and permissions above, then start and verify it. If validation fails, stop it and restore the previous executable and matching configuration/database versions.

Prepare knowledge updates in a separate working copy using the `ingest` command. Consult `ingest --help` before using `--rebuild` or `--prune`. Changes to retrieval configuration may require a rebuild. Back up the old index, stop KILO, install the validated index, and restart. Profile-only changes do not require rebuilding the index.

Back up the private environment, profiles, manuals, knowledge index, authorization database, executable and Signal account data. Stop the corresponding writer before filesystem copying SQLite or Signal state. Stop both services together when backing up both states, so the daemon remains available while KILO finishes:

```sh
sudo systemctl stop kilo.service kilo-signal.service
```

Use approved encrypted or otherwise access-controlled backup storage and restrictive permissions. Signal state contains sensitive authentication material; never commit, upload to a public repository or share it for debugging. Verify backup integrity and test recovery in an isolated environment without connecting a duplicate Signal identity. Restart after the backup if appropriate.

## 9. Existing Signal deployment migration

Plan an approved maintenance window. Prepare KILO, its private configuration and index without starting its Signal daemon. Record the existing application/daemon unit names, account data path, user, enablement and configuration. Preserve the old executable, configuration and original account data. Do not use two daemons concurrently against the same identity, even from different copies of its state.

At cutover:

1. Stop the old application, then the old Signal daemon. Confirm both are inactive and no other process uses the account data. Disable the old units to prevent accidental boot-time startup.
2. Make a protected, consistent backup of the stopped account state. Copy it to `/var/lib/kilo-signal`, preserving the full directory contents and hidden files; set ownership to `kilo:kilo` and restrict access. Do not merge into unrelated existing account data. Confirm the copy is compatible with the installed daemon version and contains only the intended account.
3. Start the new KILO service and validate the Signal account, messaging, access rules and document answers. Enable both new units only after acceptance.
4. Keep the old application available but inactive. Document which copy of the Signal state is authoritative.

Rollback requires stopping and disabling both new services before starting the old ones. Once the new daemon has connected, its Signal state may have advanced; the original copy can be stale. Do not blindly start the old daemon against stale state or restore an old Signal backup. With both daemons stopped, preserve the latest state and arrange a compatible transfer back to the original location and ownership before starting the old services. Confirm rollback compatibility and account recovery with the installed signal-cli version before cutover. Restore the old units' original enablement settings and verify messaging. Never delete or unregister the production account as part of cleanup.

Retire any separate temporary development account only after successful acceptance and confirmation of which account is being removed.
