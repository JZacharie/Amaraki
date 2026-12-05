# Évaluation de `obra/superpowers` (`planning` & `verification`) sur `Amaraki`

**Issue :** [JZacharie/Amaraki#46](https://github.com/JZacharie/Amaraki/issues/46)
**Date :** 2026-12-05
**Périmètre :** `.agents/skills/planning/SKILL.md`, `.agents/skills/verification/SKILL.md`

---

## 1. Contexte et sélection des patterns

[`obra/superpowers`](https://github.com/obra/superpowers) propose 15 skills agentiques structurant le cycle complet de développement (`brainstorming`, `writing-plans`, `executing-plans`, `subagent-driven-development`, `test-driven-development`, `verification-before-completion`, `requesting-code-review`, etc.).

Importer l'intégralité des 15 skills créerait une redondance avec les skills globales déjà présentes sur `jo3` (`~/.agents/skills/` : `test-driven-development`, `code-review-and-quality`, `security-and-hardening`, `incremental-implementation`) et alourdirait inutilement le contexte des agents.

Nous avons donc sélectionné et adapté **2 patterns à fort levier** directement dans `.agents/skills/` sur `Amaraki` :

1. **`planning`** (inspiré de `obra/superpowers/skills/writing-plans`) → [`.agents/skills/planning/SKILL.md`](../.agents/skills/planning/SKILL.md)
   - Découpage en tranches verticales (« bite-sized tasks ») avec chemins de fichiers exacts, contrats d'interfaces (`Consumes` / `Produces`), étapes TDD explicites et section *Review Focus* (modes de défaillance critiques à couvrir par des tests).
   - Checklist d'auto-revue avant codage (`Spec coverage`, `Step precision`, `Type & name consistency`, `Failure modes covered`, `Section 9 readiness`).
2. **`verification`** (inspiré de `obra/superpowers/skills/verification-before-completion`) → [`.agents/skills/verification/SKILL.md`](../.agents/skills/verification/SKILL.md)
   - Règle stricte (*Iron Law*) : aucune affirmation de complétion sans preuve fraîche exécutée après la dernière édition.
   - Fonction de porte en 5 étapes (`IDENTIFY` → `RUN` → `READ` → `VERIFY` → `CLAIM`) et table anti-rationalisation.
   - Matrice de vérification adaptée à la Section 9 (`cargo fmt --all -- --check`, `cargo clippy -- -D warnings`, `cargo test`, `docker build` / `helm lint`, `amaraki-qa` pod readiness + `kubectl logs --tail=200` + nettoyage QA, `anti-simplification`).

---

## 2. Compatibilité `antigravity` & `opencode-ai`

Les deux skills respectent le format standard `.agents/skills/<nom>/SKILL.md` déjà utilisé par `find-skills` dans `Amaraki` :
- **Frontmatter YAML minimal** (`name`, `description`) : découvert automatiquement par `antigravity` et `opencode-ai` (chargement paresseux — seul le résumé du frontmatter est indexé au démarrage, le corps complet n'est chargé que lorsque la skill est déclenchée).
- **Agnostique au mode d'exécution** : fonctionne aussi bien en exécution mono-agent (`antigravity` natif / `opencode-ai` K8s Job) qu'en délégation par sous-agents.
- **Cohérence Section 9** : aligné avec `local-ci.sh`, `.github/workflows/build.yml`, `.github/workflows/anti-simplification.yml` et le protocole QA `amaraki-qa`.

---

## 3. Évaluation sur tâches pilotes

### Cas d'usage A — Rejeu analytique sur une tâche Rust/CI (`Amaraki#18` / routes `src/routes/`)
- **Qualité du découpage (`planning`) :** En imposant la cartographie des fichiers (`src/routes/trigger.rs`, `.github/workflows/build.yml`, `local-ci.sh`), les contrats d'interfaces et la section *Review Focus* avant d'éditer, les oublis fréquents (ex. cas limites d'authentification, désynchronisation entre `local-ci.sh` et la CI GitHub) sont identifiés dès la phase de planification.
- **Détection d'erreurs avant PR (`verification`) :** La matrice Section 9 interdit de conclure sur un simple `cargo check` ou sur un passage antérieur à la dernière édition. Elle impose l'exécution fraîche de `cargo fmt --all -- --check`, `cargo clippy -- -D warnings` et `cargo test` après le dernier commit/edit, éliminant les PR cassées sur `rustfmt` ou les warnings `clippy`.

### Cas d'usage B — Exécution réelle sur `Amaraki#46` (`antigravity`)
- **`planning`** a permis de structurer la livraison en 3 livrables bornés (`.agents/skills/planning/SKILL.md`, `.agents/skills/verification/SKILL.md`, `docs/superpowers-skills-evaluation.md`) sans toucher au code applicatif Rust ni aux skills existantes (`find-skills`).
- **`verification`** a imposé la mesure réelle de la taille des fichiers, l'exécution complète de la suite CI Rust (`cargo fmt`, `cargo clippy`, `cargo test`) et du script `.github/scripts/anti_simplification_gate.py` avant l'ouverture de la PR.

### Mesure d'empreinte et coût en tokens

Mesure directe des fichiers créés (`wc -l -w -c .agents/skills/*/SKILL.md`) :

| Skill | Lignes | Mots | Octets | Tokens estimés (au chargement) |
| :--- | :---: | :---: | :---: | :---: |
| `find-skills` (existant) | 141 | 846 | 5 472 | ~1 100 – 1 300 |
| `planning` (nouveau) | 63 | 536 | 3 693 | ~750 – 900 |
| `verification` (nouveau) | 59 | 492 | 3 056 | ~650 – 800 |
| **Total ajouts (`planning` + `verification`)** | **122** | **1 028** | **6 749** | **~1 400 – 1 700** |

- **Surcoût hors déclenchement :** quasi nul (~40 tokens par skill pour `name` + `description` dans le manifeste de découverte).
- **Surcoût à l'activation :** ~1 400 à 1 700 tokens au total (~5–10 % d'un tour de travail standard), largement compensé par la réduction des allers-retours CI/PR (échecs `clippy`/`fmt`, oublis de vérification QA ou assertions manquantes).

---

## 4. Recommandation de généralisation (Section 9)

### Verdicts par pattern
- **`verification` → ADOPTER immédiatement** sur tous les dépôts Section 9 : gain direct sur la fiabilité des PRs et zéro risque de régression.
- **`planning` → ADOPTER** pour les issues multi-fichiers ou P0/P1 (et laisser optionnel pour les correctifs triviaux mono-fichier).
- **Autres skills `obra/superpowers` (13 restantes) → NE PAS IMPORTER en bloc** : redondantes avec `~/.agents/skills/` (`test-driven-development`, `code-review-and-quality`, `security-and-hardening`) et coûteuses en contexte si chargées simultanément.

### Plan de diffusion recommandé

| Vague | Dépôts cibles | Adaptation spécifique |
| :--- | :--- | :--- |
| **Vague 1 (Pilote — Fait)** | `JZacharie/Amaraki` | `.agents/skills/planning` & `.agents/skills/verification` + matrice Rust/QA |
| **Vague 2 (Services Rust)** | `JZacharie/Pylos`, `JZacharie/Kusanagi`, `JZacharie/Mnemosyne` | Réutiliser telles quelles ; adapter uniquement les commandes de test workspace (`cargo test --workspace`) |
| **Vague 3 (Infra / GitOps)** | `JZacharie/helmscharts`, `JZacharie/jo3` | Mettre l'accent dans `verification` sur `helm lint`, `helm template`, `amaraki-qa` (`kubectl wait` + `kubectl logs --tail=200`) et le nettoyage QA |

### Ajustements recommandés avant généralisation
1. **Rester sous 80 lignes par `SKILL.md`** (comme ce pilote à ~60 lignes) pour garder un coût < 1 000 tokens par skill.
2. **Centraliser ou synchroniser** : si `opencode-ai` et `antigravity` partagent ces 2 skills sur tous les dépôts, envisager soit de les distribuer dans `~/.agents/skills/` sur `jo3` (pour les agents locaux), soit de les versionner dans `.agents/skills/` de chaque dépôt pour les Jobs K8s `opencode-ai` isolés.
