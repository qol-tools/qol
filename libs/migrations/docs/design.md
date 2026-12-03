# QoL Migrations design

How to add a migration, the two boot phases, the registries and the runners: the `qol-tray:qol-tray-data-migrations` skill.
This note keeps only the reasons behind the design.

## Why this crate exists

When a qol-tray release changes the on-disk config layout (file paths, JSON schemas, directory structure) or the cloud backend that stores user data (gist vs repo, schema version), users upgrading from an older release have data in the old shape. The daemon must either:

1. Migrate the data before anything reads it, or
2. Read both old and new shapes forever, interweaving migration code into every feature module.

Option 2 is what most projects drift into. It rots the codebase: every feature gradually accumulates "if old format do this, if new format do that" branches, and removing the legacy branch becomes scary because callers everywhere depend on it.

This crate enforces option 1, isolated from `apps/tray/src/`. Migration logic lives here and only here. Every migration stays registered, so an install from any release upgrades in one boot, and a migration that already ran costs one journal lookup.

## Pitfall guards

Each guard exists because some other project paid for the lesson.

**Strict in-order chain.** Migrations apply in registry order, period. No "newer migration first" or "skip the ones that look done". Flyway and goose both taught the industry that out-of-order application "sometimes works", which is the worst possible failure mode: it works on the dev's laptop and corrupts production.

**Per-step `.done` journal via rename-into-place.** Each completed migration writes `config_dir/migrations/applied/<name>.done` atomically (write temp, fsync, rename). Crash recovery consults the journal, not the filesystem shape. Filesystems have no transactions; a half-migrated layout can look "almost right" to a naive applies() check, and re-running the migration on partial state is how data gets duplicated or lost.

**Exclusive lock on `config_dir/.migration-lock` for both phases.** A tray app that the user double-launches during an update, or a stale daemon that didn't exit cleanly, must not race a fresh daemon's migration run. Flyway's dual-instance race is the canonical example: two runners both think they're alone, both apply the same step, one wins the rename and the other corrupts the journal.

**Install-id sentinel on remotes.** Before reading or writing any cloud-stored data, the cloud migrations write and verify a `MarkerFile { install_id, profile_id, schema_version }` on the remote. If the marker disagrees with this install, the migration aborts rather than stomp on someone else's bucket. Mastodon's S3 cross-account-stomp class of incident is the lesson here.

**Backend abstraction (`trait GistStore`).** Cloud migrations talk to a `GistStore` trait with `MemoryGistStore` for tests and `GitHubGistStore` for production. Tests never mock at the HTTP layer; they swap the backend. HTTP-layer mocking lets bugs in JSON shape, pagination, and error mapping leak past tests.

**Cross-OS portability helpers.** Sync stability between Linux, macOS and Windows hinges on a few normalisations: profile names go through NFC unicode normalisation before being compared or written, repositories get a `.gitattributes` that enforces LF endings, and path helpers normalise separators. Without these, the same profile name encoded two ways on two OSes produces two profiles, and a CRLF auto-conversion on Windows produces a sync loop.

## Why a separate crate, not an HTTP service

PreFlight has no daemon to talk to: it runs before the daemon boots. The new daemon cannot start until the layout matches, and the old daemon has already exited. An HTTP-based microservice has nothing to bind to and no client to call it.

PostAuth could technically be a service (the daemon is up by then), but the lifecycle penalty of starting one - extra process, extra socket, extra failure surface - outweighs the cost of an in-process async call. Both phases are consumed two ways:

- As a library from the qol-tray daemon (one call per phase at boot).
- As a standalone CLI via the `qol-tray-migrate` binary under `apps/tray`: `qol-tray-migrate run [--config-dir <PATH>] [--post-auth]` runs the migrations by hand, on the default config dir or another one.

Both paths share the same registries and the same migration implementations.
