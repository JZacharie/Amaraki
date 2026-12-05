# Section 9 — Bilan du Plan d'Action Post-Waves 1-4 (`Amaraki#17`)

Ce document consigne la clôture de l'EPIC [JZacharie/Amaraki#17](https://github.com/JZacharie/Amaraki/issues/17) (« [EPIC] Section 9 — Plan d'action après les Waves 1-4 »), faisant suite au plan publié sur `https://section9.p.zacharie.org` (slide 07) et aux remédiations issues de la revue technique du 29/11/2026 (`REVIEW-PROJETS-2026-11-29.md`).

## 1. Items du plan d'action initial (Waves 1-4)

| Issue | Titre / Périmètre | Statut |
| :--- | :--- | :--- |
| [JZacharie/Amaraki#10](https://github.com/JZacharie/Amaraki/issues/10) | Statut live du site | `CLOSED` |
| [JZacharie/Amaraki#12](https://github.com/JZacharie/Amaraki/issues/12) | Suite plan d'action Waves 1-4 | `CLOSED` |
| [JZacharie/Amaraki#13](https://github.com/JZacharie/Amaraki/issues/13) | Suite plan d'action Waves 1-4 | `CLOSED` |
| [JZacharie/Amaraki#14](https://github.com/JZacharie/Amaraki/issues/14) | Suite plan d'action Waves 1-4 | `CLOSED` |
| [JZacharie/Amaraki#15](https://github.com/JZacharie/Amaraki/issues/15) | Suite plan d'action Waves 1-4 | `CLOSED` |
| [JZacharie/jo3#100](https://github.com/JZacharie/jo3/issues/100) | Suite plan d'action Waves 1-4 | `CLOSED` |
| [JZacharie/Pylos#243](https://github.com/JZacharie/Pylos/issues/243) | Suite plan d'action Waves 1-4 | `CLOSED` |
| [JZacharie/Pylos#244](https://github.com/JZacharie/Pylos/issues/244) | Suite plan d'action Waves 1-4 | `CLOSED` |

## 2. Remédiations de la Revue Technique (29/11/2026)

Toutes les issues de remédiation rattachées à cet EPIC ont été livrées et closes :

| Dépôt | Issue | Objet | Statut |
| :--- | :--- | :--- | :--- |
| `JZacharie/Pylos` | [#246](https://github.com/JZacharie/Pylos/issues/246) | Course SQLite dans `section9_sit.rs` | `CLOSED` |
| `JZacharie/Pylos` | [#247](https://github.com/JZacharie/Pylos/issues/247) | Authentification sur `POST /v1/chat/completions` (PR `#250` mergée) | `CLOSED` |
| `JZacharie/Amaraki` | [#18](https://github.com/JZacharie/Amaraki/issues/18) | `cargo fmt --check`, `clippy` et `cargo test` en CI + Renovate | `CLOSED` |
| `JZacharie/Kusanagi` | [#186](https://github.com/JZacharie/Kusanagi/issues/186) | `cargo test --workspace` dans `fast-check` | `CLOSED` |
| `JZacharie/Mnemosyne` | [#63](https://github.com/JZacharie/Mnemosyne/issues/63) | `cargo test` en CI et suppression de l'auto-commit sur `main` | `CLOSED` |
| `JZacharie/jo3` | [#102](https://github.com/JZacharie/jo3/issues/102) | Tests E2E SIT réels sur les endpoints (`section9-sit.yml`) | `CLOSED` |
| `JZacharie/Moshi` | [#1](https://github.com/JZacharie/Moshi/issues/1) | Secret-Guard, tests `pytest` et épinglage des dépendances | `CLOSED` |
| `JZacharie/leclerc-mcp` | [#1](https://github.com/JZacharie/leclerc-mcp/issues/1) | `cargo test`, `fmt`/`clippy` avant build Docker + Renovate | `CLOSED` |
| `JZacharie/alexa-mcp` | [#1](https://github.com/JZacharie/alexa-mcp/issues/1) | `cargo test`, `fmt`/`clippy` avant build Docker + Renovate | `CLOSED` |
| `JZacharie/Iris` | [#5](https://github.com/JZacharie/Iris/issues/5) | Renovate et ADR sur le mode adaptatif normal/incident | `CLOSED` |

## 3. Reliquat hors chemin critique

- [JZacharie/Amaraki#16](https://github.com/JZacharie/Amaraki/issues/16) (`priority/P3`) : régénération des portraits IA des 5 agents restants (`antigravity-cli.jpg`, `antigravity-dev.jpg`, `antigravity-pr-updater.jpg`, `opencode-leclerc.jpg`, `worker-google.jpg`) en 512×512 JPEG — **LIVRÉ** via [`JZacharie/jo3@af1cac9a`](https://github.com/JZacharie/jo3/commit/af1cac9add235a90b726f27c302c64368fbad45e) (`values/ai/section9/manifests/configmap-assets.yaml`, `configmap-html.yaml`, `deployment.yaml`).
