# POC — Évaluation du skill `RinDig/icm-architect` pour les workspaces et mémoires des agents Amaraki

**Issue :** [JZacharie/Amaraki#69](https://github.com/JZacharie/Amaraki/issues/69)  
**Date :** 2026-12-08  
**Verdict :** **ADOPTION SÉLECTIVE (Catalogue `Amaraki` + convention ICM pour les workspaces/mémoires complexes ; ne pas sur-structurer les agents mono-fichier)**

---

## 1. Synthèse exécutive

| Critère | Résultat observé |
| :--- | :--- |
| **Skill évalué** | [`RinDig/icm-architect`](https://github.com/RinDig/icm-architect) (*Interpretable Context Methodology*, licence MIT) |
| **Installation CLI (`AGENT_SKILLS`)** | `skills add RinDig/icm-architect -y -a opencode` / `RinDig/icm-architect@icm-architect` → **OK** (Gen: `Safe`, Socket: `0 alerts`, Snyk: `Low Risk`) |
| **Empreinte du skill** | 1 `SKILL.md`, 4 `references/*.md`, 14 `assets/templates/*.md`, 4 scripts Python stdlib (`index.py`, `links.py`, `quotes.py`, `viz.py` — aucune dépendance pip) |
| **Test sur workspace agent réel** | Workspace `agent-issue-delivery` restructuré en ICM (`AGENTS.md` + `_shared/` + `stages/01_triage/` + `stages/02_delivery/` + `_archive/`) |
| **Réduction du bruit de contexte** | Chargement à froid par étape : **~1 194 tokens** (`AGENTS.md` + `CONTEXT.md` + `memory.md`) au lieu de **~11 293 tokens** si `archive.md` (41 450 o) est lu |
| **Intégration `Amaraki`** | Ajouté dans `builtin_skills_catalog()` (`src/capabilities.rs`) sous `RinDig/icm-architect@icm-architect` |

---

## 2. Comportement avec `AGENT_SKILLS` & `Amaraki`

### 2.1 Installation via `skills` CLI (`src/k8s.rs`)
`src/k8s.rs` supporte deux formes dans `AGENT_SKILLS` :
- `RinDig/icm-architect@icm-architect` → branche `grouped` (`skills add RinDig/icm-architect -y -g -a antigravity -a opencode -s icm-architect`)
- `RinDig/icm-architect` → branche `standalone` (`skills add RinDig/icm-architect -y -g -a antigravity -a opencode`)

Testé localement et en `amaraki-qa` : le CLI `skills` installe le skill dans `.agents/skills/icm-architect/` sans erreur ni dépendance externe.

### 2.2 Référencement dans `src/capabilities.rs`
`RinDig/icm-architect@icm-architect` est désormais catalogué dans `builtin_skills_catalog()` (`source: "github"`, `provenance_url: "https://github.com/RinDig/icm-architect"`), ce qui permet à l'UI `Amaraki` d'afficher sa provenance et sa description dans les capacités des agents.

---

## 3. Expérimentation sur un workspace agent (`agent-issue-delivery`)

### 3.1 État réel observé dans `JZacharie/amaraki-agent-memory`
Mesure des fichiers Wiki actuels (`wc -c -l ~/workspace/wiki/agents/*/*.md`) :
- `agent-product-owner` : `memory.md` (`4 939` o, `38` lignes) + `archive.md` (`58 463` o, `428` lignes) = **`63 402` o**
- `agent-issue-delivery` : `memory.md` (`3 719` o, `22` lignes) + `archive.md` (`41 450` o, `282` lignes) = **`45 169` o**
- 15 autres agents : `memory.md` minimal (`88`–`102` o, `3` lignes)

### 3.2 Structure ICM appliquée & vérifications `_tools/index.py` / `_tools/links.py`
Arborescence de test appliquée selon `icm-architect` :
```text
workspace-agent/
├── AGENTS.md                   # Routeur racine (15 lignes, 584 o)
├── memory.md                   # Mémoire active synthétique (22 lignes, 3 726 o)
├── _shared/
│   ├── _index.md               # Généré par _tools/index.py (4 lignes, 174 o)
│   └── qa-rules.md             # Règles stables QA/RBAC (11 lignes, 417 o)
├── stages/
│   ├── 01_triage/CONTEXT.md    # Contrat d'étape triage (18 lignes, 462 o)
│   └── 02_delivery/
│       ├── CONTEXT.md          # Contrat d'étape livraison/QA (19 lignes, 468 o)
│       └── output/
├── _archive/
│   └── archive.md              # Historique > 5 livraisons (282 lignes, 41 450 o)
└── _tools/
    ├── index.py                # Indexation automatique des dossiers
    └── links.py                # Vérification des liens et chemins Inputs
```

**Résultat concret de `_tools/links.py` :**
1. Lors du premier passage après déplacement de `archive.md` vers `_archive/archive.md`, `links.py` a **immédiatement détecté le lien cassé** dans `memory.md` (`./archive.md` → `8 files, 10 links and inputs checked, 1 broken`).
2. Après correction vers `_archive/archive.md`, la validation passe à **`8 files, 10 links and inputs checked, 0 broken`**.

### 3.3 Impact sur le bruit de contexte et le diagnostic mémoire (`src/memories.rs`)

| Métrique | Sans ICM (chargement plat `memory.md` + `archive.md`) | Avec ICM (chargement ciblé par étape) |
| :--- | :---: | :---: |
| **Octets chargés au démarrage** | `45 169` o (`agent-issue-delivery`) / `63 402` o (`agent-product-owner`) | **`4 772` o** (`AGENTS.md` + `01_triage/CONTEXT.md` + `memory.md`) |
| **Tokens estimés (`bytes / 4`)** | ~`11 292` – `15 850` tokens | **~`1 193` tokens** (**-89 %** vs lecture complète) |
| **Seuil `BLOATED_BYTES_THRESHOLD` (`src/memories.rs`)** | `20 480` o (respecté par `memory.md`, dépassé si `archive.md` est fusionné) | `memory.md` reste `< 4 Ko` ; `_shared/` isole les règles stables |
| **Intégrité des liens inter-fichiers** | Non vérifiée automatiquement | Vérifiée à chaque run par `python3 -I _tools/links.py` |

**Limitation identifiée dans `src/memories.rs` :**
- Le diagnostic mémoire actuel (`src/memories.rs`) analyse uniquement le fichier unique `agents/<name>/memory.md` (`DEFAULT_WIKI_REPO`).
- Si un agent adopte une arborescence ICM multi-fichiers (`_shared/`, `stages/`, `_archive/`), `src/memories.rs` continuera de noter `memory.md` comme sain (`< 20 480` o), mais **n'agrège pas encore** la taille des sous-dossiers `_shared/` ou `stages/` ni l'état de `_tools/links.py`.
- **Piste d'évolution (hors périmètre POC) :** ajouter la détection optionnelle de `AGENTS.md` / `_shared/` dans `src/memories.rs` si plusieurs agents adoptent ICM.

---

## 4. Validation QA dans `amaraki-qa`

Un Job éphémère conforme Kyverno (`runAsNonRoot: true`, `runAsUser: 1000`, `capabilities.drop: ["ALL"]`, `automountServiceAccountToken: false`, nœud `amd64`) a validé dans `amaraki-qa` :
- L'installation du skill `RinDig/icm-architect@icm-architect` via `npx -y skills add RinDig/icm-architect -y -a opencode -s icm-architect` (`SKILL.md` et `scripts/*.py` présents) ;
- L'exécution de `index.py` et `links.py` sur le workspace agent de test (`0 broken`) ;
- Le nettoyage complet du Job dans `amaraki-qa` après vérification des logs.

---

## 5. Recommandation d'usage sur `jo3` (ArgoCD)

- **Activer `RinDig/icm-architect@icm-architect` dans `AGENT_SKILLS`** uniquement pour les agents à mémoire/workflow multi-étapes (`agent-issue-delivery`, `agent-product-owner`, `antigravity-dev`) dans `JZacharie/jo3` (`values/ai/amaraki/values.yaml`).
- **Ne pas appliquer ICM** aux agents mono-tâche dont `memory.md` fait `< 200` octets (règle *Don't over-structure* d'`icm-architect`).
