# Docker preparation

Native Windows LAN (`scripts/lan-up.ps1`) stays the daily driver. These files are ready to build after the Docker-drive HDD move. Until then, only parse the compose files; do not `docker build`.

## What is here

| File | Role |
|---|---|
| `deploy/docker-compose.yml` | Postgres, Valkey, NATS, Prometheus, Grafana |
| `deploy/docker-compose.app.yml` | Game services, one-shot content build, admin on 9181 |
| `deploy/Dockerfile.rust-service` | Multi-stage Linux build of one workspace binary |
| `deploy/Dockerfile.content-tool` | One-shot content builder |
| `.dockerignore` | Keeps `target-lan/`, `local-data/`, and `.git/` out of the build context |

Images never contain Steam-derived content or secrets. Content is a volume produced by the `content-build` job from a host-mounted install. `NW_SECRET_*` comes from `deploy/.env`.

## Ports (LAN parity)

| Service | Native LAN | Compose |
|---|---|---|
| edge-http HTTPS | 8443 | 8443 published |
| edge-http ping | 8080 | 8080 published |
| edge-http inside the network | — | 443/80 available to other containers |
| rep-gateway UDP | 33435 | 33435, `NW_GATEWAY_WORKERS=1` |
| admin | 9181 | 9181 |

TLS: mount mkcert files for LAN names, or the aws-mirror certificate the launcher already trusts for the game process.

## After the HDD move

1. `docker compose -f deploy/docker-compose.yml -f deploy/docker-compose.app.yml --env-file deploy/.env config`
2. Build content: compose profile `content` with `NW_GAME_DIR` pointing at the Steam install of build 25810808.
3. `docker compose ... up --build` and `just test-infra` against the compose Postgres/Valkey/NATS.
4. Keep native LAN until that smoke is green.
