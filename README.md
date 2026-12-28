# CloudLess

**Client-side encrypted backup with chunk deduplication, multi-storage support, and self-hosting.**

CloudLess is a backup engine, not a sync tool. Files are chunked, hashed, compressed, and encrypted entirely on your device before leaving it. The server never sees plaintext data.

![CloudLess dashboard showing security status, encryption details, and quick backup actions](docs/assets/dashboard-screenshot.png)

---

## Features

- **Zero-knowledge encryption**: AES-256-GCM with per-file data encryption keys (DEKs) wrapped by a user key-encryption key (KEK). The server stores only ciphertext.
- **Content-addressed deduplication**: chunks deduplicated by a keyed hash (HMAC-SHA256 under a key derived from the DEK) of the plaintext; duplicate content uploaded once per user and storage.
- **Multiple storage backends**: AWS S3, Google Drive, Microsoft OneDrive (all via user OAuth), SFTP, and local filesystem for dev/test.
- **Per-device file versioning**: linear integer versions per `(backup_config_id, path)`. Each device is an independent namespace; files are never merged across devices.
- **Self-hosted mode**: run your own server with Docker Compose. By default there are no limits: every account gets every backup feature (`LIMITS_MODE=unlimited`).
- **Desktop and mobile clients**: Tauri + Leptos (WASM) client for macOS, Linux, and Windows, with Android and iOS support in progress.

---

## Architecture

CloudLess follows **hexagonal architecture** (Ports & Adapters) with a strict priority order: correctness → idempotency → recoverability → security → performance.

```
Encryption pipeline (client-side):
  read → hash (HMAC-SHA256 chunk id) → compress (zstd) → encrypt (AES-256-GCM, format v2 header) → upload

Crate layout:
  api_types/          Shared request/response DTOs
  api_server/         Axum HTTP server (PostgreSQL, JWT auth)
  cloudless_core/     Client library (backup, restore, encryption, storage adapters)
  cloudless_tauri/    Tauri desktop commands
  leptos_ui/          CSR/WASM Leptos UI (runs inside Tauri WebView)
  website/            SSR Leptos marketing + account site
  shared_ui/          Shared presentational components
  cli/                CLI utility
  recovery_cli/       cloudless-recover: offline restore with the recovery key
```

See [`docs/`](docs/) for detailed architecture documentation:
- [`docs/architecture.md`](docs/architecture.md): encryption model, backup/restore pipelines, storage backends, Env DI pattern
- [`docs/engineering/known_issues.md`](docs/engineering/known_issues.md): current known bugs and limitations

---

## Local Development

### Prerequisites

| Tool | Version | Purpose |
|------|---------|---------|
| Rust stable | ≥ 1.80 | All Rust crates |
| PostgreSQL | ≥ 16 | API server database |
| `sqlx-cli` | latest | Database migrations |
| `trunk` | 0.21.14 | Leptos/WASM frontend build |
| Node.js | ≥ 18 | Tailwind CSS compilation |

Install `sqlx-cli` and `trunk`:

```bash
cargo install sqlx-cli --no-default-features --features postgres
cargo install --locked trunk
rustup target add wasm32-unknown-unknown
```

### 1. Database setup

```bash
# Start a local PostgreSQL instance (or use an existing one)
createdb cloudless

# Set the connection URL (used by sqlx-cli and the server)
export DATABASE_URL="postgres://postgres:postgres@localhost:5432/cloudless"
```

### 2. Run migrations

```bash
cd rust/api_server
sqlx migrate run
```

### 3. API server

Create `rust/api_server/.env`:

```dotenv
DATABASE_URL=postgres://postgres:postgres@localhost:5432/cloudless
JWT_SECRET=dev_secret_change_me
FRONTEND_BASE_URL=http://localhost:3000
# No account limits (default). See rust/api_server/.env.example for LIMITS_MODE=fixed.
LIMITS_MODE=unlimited
EMAIL_PROVIDER=log
# Optional: print email bodies (password reset links) to the server log.
# EMAIL_LOG_BODY=true
HOST=127.0.0.1
PORT=9000
RUST_LOG=debug
```

With `EMAIL_PROVIDER=log` no email is sent. The server logs each email's subject and
length, never the recipient address. To get a password reset link locally, set
`EMAIL_LOG_BODY=true` (also `1`, `yes`, `on`; anything else, or unset, means off): the
body is then logged at info level with the recipient address removed. The body contains
a live reset link, so only turn this on for local development or a setup where you
trust everyone who can read the logs.

Start the server:

```bash
cargo run -p api_server
# Server listens on http://localhost:9000
```

### 4. Leptos UI (desktop frontend)

The desktop UI is a WASM app served inside Tauri's WebView. For browser-based development:

```bash
cd rust/leptos_ui
npm install                # install tailwind
trunk serve                # hot-reload dev server at http://localhost:8080
```

### 5. Tauri desktop app

```bash
# macOS / Linux
cargo tauri dev

# The command builds both the Leptos WASM frontend and the Tauri native shell.
```

### 6. Tests

```bash
# Unit + integration tests (requires DATABASE_URL set)
cargo test -p api_server
cargo test -p cloudless_core

# All workspace tests
cargo test --workspace
```

SQLX queries are checked at compile time. If you change a migration, run:

```bash
cargo sqlx prepare --workspace
```

---

## Self-Hosting

CloudLess ships a Docker Compose configuration for self-hosted deployments. By default the server applies no limits (`LIMITS_MODE=unlimited`); set `LIMITS_MODE=fixed` with `LIMIT_*` variables to give every account the same limits.

### Prerequisites

- Docker ≥ 24 with Compose v2
- A reverse proxy (Caddy, nginx, Traefik) to terminate TLS

### Setup

```bash
cd deploy/self-hosted

# Copy the example config and fill in the values
cp .env.example .env
```

Edit `.env`:

```dotenv
# Strong random password for PostgreSQL
DB_PASSWORD=change_me_strong_password

# Generate with: openssl rand -base64 32
JWT_SECRET=change_me_strong_secret

# The URL where users access the frontend (used for email links)
FRONTEND_BASE_URL=https://backup.yourdomain.com

# "log" sends nothing: no external service needed. Only the subject and length
# of each email are logged, never the recipient.
# Set to "resend" and add RESEND_API_KEY to send real emails.
EMAIL_PROVIDER=log

# With EMAIL_PROVIDER=log, set to true to print email bodies to the server log
# (recipient address removed). Bodies contain live password reset links: only for
# trusted setups. Off by default.
# EMAIL_LOG_BODY=true
```

### Start

```bash
docker compose up -d
```

The API server is available at `http://localhost:9000` by default. Point your reverse proxy at port 9000 and configure TLS.

### Storage configuration

CloudLess stores backup chunks in object storage. Configure one of:

- **AWS S3**: add `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_REGION`, `S3_BUCKET` to `.env`
- **Google Drive**: users authenticate via OAuth from the desktop app (see below)
- **OneDrive**: users authenticate via OAuth from the desktop app (see below)
- **SFTP**: specify connection details in the desktop app

### Environment variable reference

See [`deploy/self-hosted/.env.example`](deploy/self-hosted/.env.example) for the complete environment variable reference.

### Updating

```bash
docker compose pull
docker compose up -d
```

Migrations run automatically on startup.

---

## Building from Source

### API server Docker image

```bash
docker build -f rust/api_server/Dockerfile -t cloudless-api:local .
```

### Tauri desktop app

The desktop app requires OAuth credentials for Google Drive and OneDrive. You must register your own OAuth apps: you cannot use the official CloudLess app credentials (see [Google's ToS](https://developers.google.com/terms) and [Microsoft's ToS](https://learn.microsoft.com/en-us/legal/microsoft-apis/terms-of-use)).

#### Google Drive

1. Go to [Google Cloud Console](https://console.cloud.google.com/) → APIs & Services → Credentials.
2. Create an OAuth 2.0 Client ID, application type **Desktop app**.
3. Enable the **Google Drive API** for the project.
4. Copy the Client ID (no client secret needed: desktop apps use PKCE).

#### Microsoft OneDrive

1. Go to [Azure Portal](https://portal.azure.com/) → App registrations → New registration.
2. Set the redirect URI to `http://localhost` (type: Public client/native).
3. Under Authentication, enable "Allow public client flows".
4. Copy the Application (client) ID.

#### Dropbox (preview)

1. Go to the [Dropbox App Console](https://www.dropbox.com/developers/apps) → Create app → **Scoped access**, **App folder**.
2. Settings: add the redirect URI `http://localhost:3000/api/storage/dropbox/callback` and allow public clients (PKCE). No app secret is used.
3. Permissions: `account_info.read`, `files.metadata.read`, `files.content.read`, `files.content.write`.
4. Copy the App key into `DROPBOX_APP_KEY`. A different redirect URI can be set with `DROPBOX_REDIRECT_URI` (it must include the port and be registered).

Details: [`docs/engineering/dropbox-design.md`](docs/engineering/dropbox-design.md).

#### Build with your credentials

Set the variables as environment variables before building. They are baked into the binary at compile time:

```bash
export GOOGLE_CLIENT_ID=your_google_client_id
export GOOGLE_CLIENT_SECRET=your_google_client_secret  # required by Google for Desktop app clients
export ONEDRIVE_CLIENT_ID=your_microsoft_application_id
export DROPBOX_APP_KEY=your_dropbox_app_key          # optional, Dropbox preview
export API_BASE_URL=https://your-api-server.example.com

cargo tauri build
# Output: rust/tauri/target/release/bundle/
```

For local development, put these in `rust/tauri/.env`:

```dotenv
GOOGLE_CLIENT_ID=your_google_client_id
GOOGLE_CLIENT_SECRET=your_google_client_secret
ONEDRIVE_CLIENT_ID=your_microsoft_application_id
DROPBOX_APP_KEY=your_dropbox_app_key
API_BASE_URL=http://localhost:9000
```

The desktop app embeds the Leptos WASM frontend. `trunk` is invoked automatically by the Tauri build process.

---

## Contributing

We follow the **Ports & Adapters** pattern strictly. See [`CONTRIBUTING.md`](CONTRIBUTING.md) for the full guide: dev workflow, layer boundaries, coding conventions, testing requirements, and PR process. For the deep-dive architectural reference, see [`docs/contributing.md`](docs/contributing.md).

---

## Security

CloudLess is designed so the server never sees plaintext data. The threat model and security invariants are documented in [`docs/threat-model.md`](docs/threat-model.md).

To report a vulnerability, see [`SECURITY.md`](SECURITY.md); please do not open a public issue.

---

## Documentation

| Document | Contents |
|----------|----------|
| [`docs/architecture.md`](docs/architecture.md) | Full system architecture reference |
| [`docs/contributing.md`](docs/contributing.md) | Deep-dive contribution guide and patterns |
| [`docs/threat-model.md`](docs/threat-model.md) | Security threat model |
| [`docs/recovery-without-cloudless.md`](docs/recovery-without-cloudless.md) | Recovery without CloudLess: what the app writes to your storage, what it reveals, how to turn it off, limits |
| [`docs/recovery-cli.md`](docs/recovery-cli.md) | Recovering files without CloudLess using only the recovery key (`cloudless-recover`) |
| [`docs/engineering/known_issues.md`](docs/engineering/known_issues.md) | Current known bugs |
| [`docs/engineering/release-recovery-cli.md`](docs/engineering/release-recovery-cli.md) | Maintainers: how a `cloudless-recover` release is made (tag, guard, draft release, attestations) |
| [`docs/engineering/mobile-ui.md`](docs/engineering/mobile-ui.md) | Phone UI: the `mobile` build, Tauri configs per platform, navigation and back, sheets, safe areas, native plugins, lint rules, tests and the real-phone checklist |
| [`CONTRIBUTING.md`](CONTRIBUTING.md) | How to contribute: setup, PR process, coding conventions |
| [`SECURITY.md`](SECURITY.md) | How to report a vulnerability |
| [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md) | Community standards |

---

## License

[AGPL-3.0](LICENSE)
