# VM staging handoff

Merged `dev` revision for the Rust-only cutover:

```text
6588bab3072e372647d1b8b4e7e1ba408c81f337
```

Target VM and checkout path:

```text
sun@192.168.1.183
~/repos/testEndpoint
```

## Current VM state

`~/repos/testEndpoint` exists but is not a Git repository. It contains a legacy Python deployment and a local `.env` file:

```text
app.py
compose.yaml
Dockerfile
.dockerignore
endpoint_client.py
.env
requirements.txt
```

Do not delete or overwrite this directory before preserving the local `.env` and any required deployment configuration.

## 1. Inspect and back up the legacy directory

Connect to the VM:

```sh
ssh sun@192.168.1.183
```

Inspect the directory and the container state without printing secret values:

```sh
cd ~/repos
date -u +%Y%m%dT%H%M%SZ
find testEndpoint -maxdepth 1 -mindepth 1 -printf '%f\n' | sort
docker compose -f testEndpoint/compose.yaml ps
```

Create a timestamped backup. Replace `YYYYMMDDTHHMMSSZ` with the value returned by `date` above:

```sh
mv ~/repos/testEndpoint ~/repos/testEndpoint.legacy-YYYYMMDDTHHMMSSZ
```

The move is reversible:

```sh
mv ~/repos/testEndpoint.legacy-YYYYMMDDTHHMMSSZ ~/repos/testEndpoint
```

## 2. Clone and verify the merged `dev` revision

```sh
git clone https://github.com/kusunz/llm-endpoint-tester.git ~/repos/testEndpoint
cd ~/repos/testEndpoint
git checkout dev
git pull --ff-only origin dev
git branch --show-current
git rev-parse HEAD
```

Expected output:

```text
dev
6588bab3072e372647d1b8b4e7e1ba408c81f337
```

If `origin/dev` has advanced, record the checked-out SHA and validate that merged revision instead. Do not use an uncommitted working tree.

## 3. Restore only required local configuration

The Rust image does not require the legacy Python files. Copy or recreate only required environment configuration after reviewing it:

```sh
cp ~/repos/testEndpoint.legacy-YYYYMMDDTHHMMSSZ/.env ~/repos/testEndpoint/.env
chmod 600 ~/repos/testEndpoint/.env
```

Never commit `.env`. Check it remains ignored:

```sh
git check-ignore -v .env
git status --short
```

`ENDPOINT_TESTER_BIND` defaults to `127.0.0.1`. Keep this default unless trusted LAN access is specifically required. Do not expose the application publicly because it accepts provider credentials.

## 4. Docker staging validation

Run from the verified `dev` checkout:

```sh
cd ~/repos/testEndpoint
git branch --show-current
git rev-parse HEAD
docker compose up --build --wait
curl -fsS http://127.0.0.1:8501/_stcore/health
docker compose ps
docker compose down
```

Required evidence:

- branch is `dev`;
- exact commit SHA is recorded;
- `docker compose up --build --wait` exits successfully;
- health endpoint returns success;
- `docker compose ps` shows the service healthy;
- `docker compose down` completes;
- image runs as the configured non-root user.

Check the container user while the service is running:

```sh
docker compose exec endpoint-tester id -u
```

Expected output:

```text
65532
```

## 5. Failure handling

Collect non-secret diagnostics:

```sh
docker compose ps
docker compose logs --no-color --tail=200 endpoint-tester
docker compose down
```

Do not paste `.env`, API keys, request headers, or provider responses containing credentials into tickets, pull requests, or chat.

Rollback to the legacy directory only if needed:

```sh
cd ~/repos
mv testEndpoint testEndpoint.failed-YYYYMMDDTHHMMSSZ
mv testEndpoint.legacy-YYYYMMDDTHHMMSSZ testEndpoint
```

Re-check the legacy deployment instructions before starting it. The legacy Python runtime is not part of the current repository or supported release path.

## Promotion gate

Do not promote `dev` to `main` until VM staging succeeds for the verified revision and the deployment evidence is recorded.
