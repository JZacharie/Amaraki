# POC — Évaluation d'OpenSRE (diagnostic CI/CD) et des skills open-standard (`stitch-skills`, `superpowers`, `mcpfs`)

**Issue :** [JZacharie/Amaraki#61](https://github.com/JZacharie/Amaraki/issues/61)  
**Date :** 2026-12-07  
**Périmètre :** Diagnostic CI/CD en lecture seule (`Tracer-Cloud/opensre`), catalogue de skills (`google-labs-code/stitch-skills`, `obra/superpowers`), outillage filesystem MCP (`openai/mcpfs`).

---

## Synthèse exécutive (Verdicts)

| Cible évaluée | Verdict | Décision d'intégration Section 9 |
| :--- | :---: | :--- |
| **`Tracer-Cloud/opensre`** | **ADOPTION HYBRIDE (Lecture seule)** | Réutiliser les collecteurs déterministes (`ci_analytics` / `ci_health_scan`, **0 token LLM**) en pré-filtre de `jira-pr-validator` / `agent-delivery-orchestrator`. **Ne pas** remplacer `agent-issue-delivery` par l'agent complet. |
| **`obra/superpowers`** | **ADOPTER (`systematic-debugging`)** | Compléter `planning` et `verification` (déjà pilotés via [#46](https://github.com/JZacharie/Amaraki/issues/46)) par `.agents/skills/systematic-debugging/SKILL.md` (< 50 lignes) et référencer ces skills dans `builtin_skills_catalog()`. |
| **`google-labs-code/stitch-skills`** | **ADOPTION SÉLECTIVE** | Référencer `design-md` et `taste-design` dans le catalogue `Amaraki` pour le design system Web UI. Ne pas activer les 14 autres skills tant que le serveur Stitch MCP (`STITCH_API_KEY`) n'est pas déployé. |
| **`openai/mcpfs`** | **NO-GO (Rejet)** | Prototype non-production en **lecture seule** (`FUSE` / `virtio-fs`), incompatible avec le durcissement K8s/CIS (`amaraki-sa`, absence de `/dev/fuse` / `SYS_ADMIN`) et redondant avec les outils natifs. |

---

## 1. Évaluation d'`OpenSRE` (`Tracer-Cloud/opensre`) en lecture seule

### 1.1 Architecture observée
- **Langage & dépendances :** Python `>= 3.12`, **154 paquets** installés via `uv` (`anthropic`, `openai`, `litellm`, `kubernetes`, `fastapi`, `mcp`, `boto3`, etc.). Statut officiel : *Public Alpha*.
- **Séparation clé dans `integrations/github/tools/` :**
  1. **Modules déterministes (0 token LLM) :**
     - `ci_health_scan` (`scan_repositories`, `classify_rollup`) : interrogation GraphQL groupée des `statusCheckRollup` sur les PRs et branches.
     - `ci_analytics` (`collect_runs`, `compute_report`) : agrégation REST des exécutions GitHub Actions, taux d'échec, temps passé en rouge sur `main`, classification `SOURCE` / `CI` / `UNRESOLVED`.
  2. **Boucle agentique LLM (`ci_fix`) :**
     - Troncature stricte des logs dans `integrations/github/tools/ci_fix/context.py` : `_MAX_LOG_CHARS = 7000` par job en échec et `_MAX_TASK_LOG_CHARS = 18000` au total par tâche (~1 750 à ~4 500 tokens de logs).
     - Nécessite une clé LLM externe (`ANTHROPIC_API_KEY` / `OPENAI_API_KEY` / gateway OpenSRE) absente par défaut des Jobs `amaraki-sa`.

### 1.2 Tests empiriques en lecture seule sur 3 échecs CI récents de `JZacharie`

Les collecteurs `ci_health_scan` et `ci_analytics` d'OpenSRE (fenêtre 7 jours) ont été exécutés en lecture seule avec `GH_TOKEN`, et confrontés aux logs bruts des jobs via `gh api` :

| Dépôt / Run ID | Branche / Workflow | Cause racine réelle (logs `gh api`) | Classification OpenSRE (`ci_analytics`) | Coût LLM OpenSRE (collecte) |
| :--- | :--- | :--- | :--- | :---: |
| **`JZacharie/Amaraki`** [`#47498543417`](https://github.com/JZacharie/Amaraki/actions/runs/47498543417) | `fix/issue-26-env-audit` / *Amaraki CI & Build* | `clippy::too_many_arguments` (`src/k8s.rs:426`, 9/7 args avec `-D warnings`) | `SOURCE` (récupéré par run `47499288958`) | **0 token** |
| **`JZacharie/Pylos`** [`#47621781212`](https://github.com/JZacharie/Pylos/actions/runs/47621781212) | `dependabot/cargo/cargo-13da20fcb9` / *02 · PR — Tests & Checks* | `deprecated` `rustls::crypto::ring::default_provider` (`crates/pylos-server/src/main.rs:14:35`, `-D warnings`) | `SOURCE` (récupéré par run `47625466425`) | **0 token** |
| **`JZacharie/Iris`** [`#47491818811`](https://github.com/JZacharie/Iris/actions/runs/47491818811) | `feat/issue-7-auth-hitl-moshi-tls` / *01 · PR — Rust Format, Clippy & Tests* | `clippy::expect_used` (`crates/iris-server/src/auth.rs:289:9`) | `SOURCE` (récupéré par run `47494498527`) | **0 token** |

**Mesures complémentaires (`ci_health_scan` + `ci_analytics` 7j) :**
- `scan_repositories` sur `Amaraki`, `Pylos`, `Iris` : **0,65 s**, coût GraphQL **6** points (sur 5 000/h).
- `ci_analytics` (7 jours) :
  - `Amaraki` : `184` exécutions (`99` PR, `85` `main`), `2` échecs PR (`47286636840` `UNRESOLVED`, `47498543417` `SOURCE`), `0,0 h` rouge sur `main`.
  - `Pylos` : `141` exécutions (`79` PR, `61` `main`), `3` échecs PR (`SOURCE`), `2` échecs `main` (`21,31 h` cumulées en rouge).
  - `Iris` : `20` exécutions (`12` PR, `8` `main`), `1` échec PR (`SOURCE`), `0,0 h` rouge sur `main`.

### 1.3 Comparaison précision & coût en tokens vs agents actuels

| Critère | OpenSRE (hybride lecture seule + `ci_fix`) | Agents Section 9 (`agent-delivery-orchestrator` + `agent-issue-delivery`) |
| :--- | :--- | :--- |
| **Pré-diagnostic / Triage CI** | **0 token LLM** (`ci_health_scan` + `ci_analytics`) | **0 token LLM** dans le pré-check Python de `agent-delivery-orchestrator` |
| **Contexte logs envoyé au LLM** | Borné à **7 000 chars/job** (`18 000` chars max ≈ **1,7k–4,5k tokens**) | Variable selon l'agent (~15k–35k+ tokens par tour complet avec contexte dépôt) |
| **Précision Rust / K8s / QA** | Bonne sur logs standardisés (`clippy` / `cargo`), mais ignore `amaraki-qa`, Helm et `anti-simplification` | **Supérieure** sur l'écosystème Section 9 (intègre QA `amaraki-qa`, `helm lint`, Mnemosyne RAG) |
| **Empreinte runtime** | Lourde (154 dépendances Python, image dédiée nécessaire) | Déjà intégré dans `Amaraki` (Rust) et `antigravity-cli` |

**Recommandation :**
1. **Conserver** `agent-issue-delivery` et `agent-delivery-orchestrator` pour l'exécution et la validation QA.
2. **Adopter les heuristiques d'OpenSRE** : troncature bornée des logs en échec (`7 000` chars tail par job / `18 000` chars max) et métriques `ci_analytics` (`SOURCE` vs `UNRESOLVED`, heures rouges sur `main`) dans `jira-pr-validator` / `agent-delivery-orchestrator`.

---

## 2. Sélection des skills `stitch-skills` et `superpowers` pour `AGENT_SKILLS`

### 2.1 `obra/superpowers` (15 skills analysées)
Suite au pilote [#46](https://github.com/JZacharie/Amaraki/issues/46) (`planning` et `verification`), l'audit des 13 skills restantes montre :
- **À intégrer immédiatement (`ADOPTER`) :**
  - **`systematic-debugging`** → adapté en version concise dans [`.agents/skills/systematic-debugging/SKILL.md`](../.agents/skills/systematic-debugging/SKILL.md) (protocole 4 phases : *Root Cause Investigation → Pattern Analysis → Hypothesis & Testing → Implementation*, avec disjoncteur à 3 tentatives). Complète directement le diagnostic d'échecs CI/QA pour `@agent-issue-delivery` et `@antigravity-dev`.
- **À considérer ultérieurement (optionnel) :**
  - `requesting-code-review` / `receiving-code-review` (en version condensée < 80 lignes pour le flux PR).
- **À ne pas importer en bloc (`REDONDANT`) :**
  - `test-driven-development`, `subagent-driven-development`, `using-git-worktrees`, `executing-plans`, `brainstorming`, `writing-skills` sont déjà couverts par `~/.agents/skills/` ou le protocole Section 9.

### 2.2 `google-labs-code/stitch-skills` (16 skills analysées)
La majorité des skills `stitch-skills` (`stitch-design/*`, `stitch-loop`, `react-vite-dashboard`, `remotion`) supposent l'activation du serveur **Stitch MCP** (`https://stitch.googleapis.com/mcp` + `STITCH_API_KEY`) et/ou une stack React/Vite :
- **2 skills retenues pour le catalogue `Amaraki` (`builtin_skills_catalog`) :**
  1. `google-labs-code/stitch-skills@design-md` — Synthèse de système de design sémantique (`DESIGN.md`), utile pour homogénéiser les interfaces Web UI (`Amaraki`, `Iris`, `jira-pr-validator`).
  2. `google-labs-code/stitch-skills@taste-design` — Règles de qualité visuelle et d'ergonomie UI sans verrouillage sur un framework React.
- **14 autres skills (`DIFFÉRÉ`) :** Dépendance bloquante à `STITCH_API_KEY` ou ciblant React Native / Remotion / shadcn-ui non utilisés sur le cœur des cockpits actuels.

### 2.3 Configuration `AGENT_SKILLS` recommandée
- **`@agent-issue-delivery` :** `find-skills`, `planning`, `verification`, `systematic-debugging` (+ skills locales `~/.agents/skills/`).
- **`@antigravity-dev` :** `find-skills`, `planning`, `verification`, `systematic-debugging`, et ponctuellement `google-labs-code/stitch-skills@design-md` sur les issues Web UI.

---

## 3. Évaluation d'`openai/mcpfs` dans les Jobs conteneurisés

### 3.1 Analyse technique (`README.md`, `Cargo.toml`)
`openai/mcpfs` est un workspace Rust (`mcpfs`, `mcpfs-fusefs`, `mcpfs-virtiofs`, `mcpfs-vfs`, `mcpfs-ioctl`) qui expose des serveurs MCP sous forme de système de fichiers **en lecture seule** via Linux FUSE (`/dev/fuse` + `fusermount3`) ou QEMU `vhost-user` `virtio-fs`.

### 3.2 Comparaison avec les outils natifs des Jobs Amaraki

| Critère | `openai/mcpfs` | Outils natifs (`antigravity` / `opencode-ai`) |
| :--- | :--- | :--- |
| **Écriture de code** | **Non supportée** (montage `-o ro` uniquement) | **Natif** (`write_file`, `edit_file`, `apply_patch`) |
| **Maturité** | Explicitement *« developer demo and is not production ready »* | **Production** |
| **Sécurité Kubernetes / CIS** | Exige `/dev/fuse` + `fusermount3` ou privilèges VM `virtio-fs` (incompatible pods non-privilégiés `amaraki-sa`) | **Conforme CIS** (aucun device hôte ni privilège FUSE requis) |
| **Latence & Résilience** | Pré-charge le catalogue de tous les serveurs au montage (un serveur lent bloque tout le montage) | Connexion MCP native directe (HTTP/SSE/stdio) par serveur |

**Verdict : NO-GO.** `openai/mcpfs` n'apporte aucun gain par rapport aux outils natifs de lecture/écriture et aux clients MCP déjà intégrés dans les Jobs conteneurisés Amaraki ; son déploiement introduirait au contraire une régression de sécurité et de stabilité.
