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

For a fresh installation, register or link exactly one approved Signal account using the installed version's instructions. Run registration commands under the service account with `--config /var/lib/kilo-signal` (for example, `sudo -u kilo /usr/local/bin/signal-cli --config /var/lib/kilo-signal listAccounts` to inspect registered accounts). Do not register an existing production number again merely to migrate it. See sections 9 and 10 instead.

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
- Confirm `ping`, `/help`, `/about`, an approved quick reference, and a known document question with accurate citations.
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

Create a manual snapshot before upgrades, substantial configuration changes, or server maintenance. On the deployed Linux host, from the repository:

```sh
sudo bash deploy/backup.sh
```

The script requires Bash, GNU tar/gzip, coreutils, util-linux (`flock`), sudo and systemd. It stops KILO first and then the Signal daemon, archives the files while both are inactive, and attempts to restart previously running services even on failure. If both services were already inactive, it leaves them inactive. It refuses mixed or unexpected service states. Do not run it while another process is writing the index or account state. Allow a maintenance window; requests may be interrupted or lost.

Snapshots are stored under `/var/backups/kilo/snapshots/` (root-only), named `kilo-YYYYMMDDTHHMMSSZ.tar.gz` with a matching `.sha256` file. Each contains `manifest.txt` (versions, OS, architecture and executable hash), `/opt/kilo` (binary, environment, configuration, profiles, manuals and index), `/var/lib/kilo`, `/var/lib/kilo-signal`, and both installed systemd units, with relative archive paths. The script verifies the archive and checksum; it does not schedule backups, prune them, or copy them off-server. The OS, signal-cli installation, runtime socket, logs, monitoring and systemd drop-ins are not included.

Keep the archive and checksum together. For example, substituting the actual filename:

```sh
sudo sh -c 'cd /var/backups/kilo/snapshots && sha256sum -c kilo-YYYYMMDDTHHMMSSZ.tar.gz.sha256'
systemctl is-active kilo.service kilo-signal.service
```

Check that the service status matches the pre-backup state. If the backup or restart fails, inspect both services before retrying. Record the actual deployed Git revision separately; the source checkout may be newer than the installed binary.

The archive contains credentials, local information and Signal authentication material. Keep it root-only, never commit it, and use only approved, appropriately protected storage and transfer methods. A copy on the same disk does not protect against disk failure. If recovery from disk failure is required, keep a verified independent copy using existing approved storage protections. No dedicated encryption tool is required by KILO. A checksum detects corruption, not authenticity; restore only trusted snapshots.

## 9. Existing Signal deployment migration

Plan an approved maintenance window. Prepare KILO, its private configuration and index without starting its Signal daemon. Record the existing application/daemon unit names, account data path, user, enablement and configuration. Preserve the old executable, configuration and original account data. Do not use two daemons concurrently against the same identity, even from different copies of its state.

At cutover:

1. Stop the old application, then the old Signal daemon. Confirm both are inactive and no other process uses the account data. Disable the old units to prevent accidental boot-time startup.
2. Make a protected, consistent backup of the stopped account state. Copy it to `/var/lib/kilo-signal`, preserving the full directory contents and hidden files; set ownership to `kilo:kilo` and restrict access. Do not merge into unrelated existing account data. Confirm the copy is compatible with the installed daemon version and contains only the intended account.
3. Start the new KILO service and validate the Signal account, messaging, access rules and document answers. Enable both new units only after acceptance.
4. Keep the old application available but inactive. Document which copy of the Signal state is authoritative.

Rollback requires stopping and disabling both new services before starting the old ones. Once the new daemon has connected, its Signal state may have advanced; the original copy can be stale. Do not blindly start the old daemon against stale state or restore an old Signal backup. With both daemons stopped, preserve the latest state and arrange a compatible transfer back to the original location and ownership before starting the old services. Confirm rollback compatibility and account recovery with the installed signal-cli version before cutover. Restore the old units' original enablement settings and verify messaging. Never delete or unregister the production account as part of cleanup.

Keep separate development accounts independent of the production identity. Never unregister a production account to clean up a migration.


## 10. Restore or move a KILO deployment

Restore manually when necessary; no automated installer is required. The backup and isolated extraction/database checks have passed on Debian 13 ARM64 with KILO 1.0.0 and signal-cli 0.14.8. A full fresh-host cutover has not yet been rehearsed.

### Prepare a final snapshot

For a planned move, prepare the target first. Record source enablement, then stop and disable the source before taking the final backup:

```sh
sudo systemctl stop kilo.service
sudo systemctl stop kilo-signal.service
sudo systemctl disable kilo.service kilo-signal.service
systemctl is-active kilo.service kilo-signal.service
systemctl is-enabled kilo.service kilo-signal.service
sudo bash deploy/backup.sh
```

Confirm both units report `inactive` and `disabled` (these checks can return nonzero). The backup leaves them stopped. If the backup fails, abort the migration and inspect the source; restore its original enablement and running state if returning to service. Transfer the verified final archive and checksum through an approved channel. Fence the old host against startup of either service (power it off after transfer, for example). Disabling alone does not prevent manual startup. For disaster recovery, use the newest available verified snapshot and ensure the original host cannot reconnect. An older snapshot may have stale Signal state or omit recent authorization changes.

### Extract and verify offline

On a fresh compatible systemd Linux host, install signal-cli at `/usr/local/bin/signal-cli` and SQLite (`sqlite3` on Debian). Use the same signal-cli version as the snapshot and compatible runtime libraries. Create the `kilo` system account as in section 2, but do not create the application/state directories, install units or register another Signal account. Do not start a daemon. Use a trusted archive and matching checksum in a protected directory.

```sh
ARCHIVE=/secure/path/kilo-YYYYMMDDTHHMMSSZ.tar.gz
sudo sh -c 'cd "$(dirname "$1")" && sha256sum -c "$(basename "$1").sha256"' sh "$ARCHIVE"
STAGE=$(sudo mktemp -d /var/tmp/kilo-restore.XXXXXX)
sudo tar -tzf "$ARCHIVE" >/dev/null
sudo tar -xzf "$ARCHIVE" --no-same-owner -C "$STAGE"
sudo cat "$STAGE/manifest.txt"
sudo sha256sum "$STAGE/opt/kilo/kilo-assistant"
sudo sqlite3 -readonly "$STAGE/opt/kilo/knowledge.db" 'PRAGMA integrity_check;'
sudo sqlite3 -readonly "$STAGE/var/lib/kilo/bot.db" 'PRAGMA integrity_check;'
```

Stop if any command fails. Compare the executable hash with the manifest, confirm both SQLite checks print exactly `ok`, and inspect the required configuration, profile, and nonempty Signal state locally. Do not print credentials or account identifiers. Check architecture with `uname -m` and the installed daemon version with `signal-cli --version`. If the binary is incompatible, build the exact deployed revision on the target and install that binary instead. Do not proceed with a corrupt or incompatible snapshot. For an offline verification only, remove the staging directory and stop here.

### Install and start

Confirm the destination is fresh: `/opt/kilo`, `/var/lib/kilo`, `/var/lib/kilo-signal` and both `/etc/systemd/system/kilo*.service` files must not exist, and neither unit nor any other daemon may be running for the account. Do not use these commands to overwrite an existing installation. Confirm the staged tree contains only the expected regular files and directories; do not copy unexpected links or special files. From the same shell with `STAGE` set:

```sh
sudo cp -a --no-preserve=ownership "$STAGE/opt/kilo" /opt/kilo
sudo cp -a --no-preserve=ownership "$STAGE/var/lib/kilo" /var/lib/kilo
sudo cp -a --no-preserve=ownership "$STAGE/var/lib/kilo-signal" /var/lib/kilo-signal
sudo chown -R root:kilo /opt/kilo
sudo find /opt/kilo -type d -exec chmod 0750 {} +
sudo find /opt/kilo -type f -exec chmod 0640 {} +
sudo chmod 0750 /opt/kilo/kilo-assistant
sudo chown -R kilo:kilo /var/lib/kilo /var/lib/kilo-signal
sudo find /var/lib/kilo /var/lib/kilo-signal -type d -exec chmod 0700 {} +
sudo find /var/lib/kilo /var/lib/kilo-signal -type f -exec chmod 0600 {} +
sudo install -o root -g root -m 0644 "$STAGE/etc/systemd/system/kilo.service" "$STAGE/etc/systemd/system/kilo-signal.service" /etc/systemd/system/
sudo systemd-analyze verify /etc/systemd/system/kilo.service /etc/systemd/system/kilo-signal.service
sudo systemctl daemon-reload
sudo -u kilo sh -c 'cd /opt/kilo && ./kilo-assistant --version'
```

If a rebuild is needed, install its executable with the permissions in section 2 before the version check. Review the restored configuration and grants, provider access, and any host-specific settings. If a step fails, leave the services stopped and correct the partial installation before proceeding. Only after confirming the source is fenced and the target is approved for operation:

```sh
sudo systemctl start kilo-signal.service
sudo systemctl start kilo.service
sudo journalctl -u kilo.service -n 30 --no-pager
```

Run the applicable acceptance checks in section 6. Enable the services only after messaging and authorization checks pass. Recreate any approved host-specific monitoring and record the target as authoritative. Remove the temporary extracted copy with `sudo rm -rf -- "$STAGE"` after verifying that `STAGE` is the dedicated temporary directory. Retain the protected original archive.

If the move is cancelled before the target daemon connects, fence the target and resume the source with its original enablement. Once the target daemon has connected, its account state may have advanced. Stop and disable it, take a fresh backup of that state, fence it, and arrange a compatible offline transfer back before restarting the source. Never start two copies or blindly restore stale Signal state. A failed Signal recovery requires the approved account recovery procedure, not repeated starts or unregistering the account.
