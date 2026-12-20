# Évaluation — Contexte graphe de code & observabilité live des agents (Patchbay)

**Issue :** [JZacharie/Amaraki#87](https://github.com/JZacharie/Amaraki/issues/87)  
**Date :** 2026-12-20  
**Verdict :** **ADOPTION INCRÉMENTALE — module `src/code_graph.rs` + endpoint `GET /api/agents/live-map` intégrés**

---

## 1. Synthèse & Décision d'architecture

| Axe évalué | Référence veille | Décision dans `Amaraki` |
| :--- | :--- | :--- |
| **Contexte graphe de code avant exploration brute** | Code graphs (Google Cloud Spanner / `graphify` / `repowise`) | Ajout de `src/code_graph.rs` (extracteur pur Rust sans dépendance externe, avec détection prioritaire de `graphify-out/GRAPH_REPORT.md` et `.repowise/`) exposé via `GET /api/code-graph`. |
| **Mesure d'impact tokens / durée** | OpenObserve `antigravity_llm_usage` & `ai_code_metrics` | Estimateur de compression intégré (`TokenSavingsEstimate`) + requêtes SQL prêtes à l'emploi pour le suivi avant/après dans OpenObserve. |
| **Vue live synthétique des agents** | [ktataa/patchbay](https://github.com/ktataa/patchbay) | Ajout de `GET /api/agents/live-map` retournant nœuds (`active` / `idle` / `degraded`), arêtes (`channel -> agent -> issue`) et synthèse `tokens` / `cache_hit_ratio`. |

---

## 2. Injection de contexte graphe de code (`src/code_graph.rs`)

### Ordre de résolution des sources
1. `graphify-out/GRAPH_REPORT.md` (`CodeGraphSource::GraphifyReport`) — prioritaire si déjà généré dans le dépôt cible.
2. `.repowise/` (`CodeGraphSource::RepowiseIndex`) — index sémantique/graphe existant (déjà exclu dans `.graphifyignore`).
3. Extracteur léger intégré (`CodeGraphSource::BuiltinAstLite`) — repli autonome sans binaire ni base externe :
   - Ignore les répertoires bruyants (`.git`, `target`, `node_modules`, `.repowise`, `__pycache__`, `.venv`, `dist`, `build`, `vendor`).
   - Borne strictement le scan (`max_files = 500`, `max_file_bytes = 256 KiB`, `max_symbols_per_file = 12`).
   - Extrait les symboles publics (`pub fn`, `pub struct`, `pub enum`, `pub trait`, `def`, `class`, `export function/class/interface/type`, `func`).
   - Résout les dépendances internes (`mod`, `use crate::`, `import` / `from ... import`).
   - Classe les fichiers centraux par références entrantes (`incoming_refs`) puis nombre de symboles.
   - Tronque le Markdown injecté à `context_char_budget` (par défaut `4 000` caractères) en respectant les frontières UTF-8.

### Mesure locale reproductible sur `JZacharie/Amaraki`

| Métrique | Exploration brute (dépôt complet) | Contexte graphe borné (`4 000` car.) | Gain |
| :--- | :---: | :---: | :---: |
| **Fichiers scannés** | `46` (`.rs`: 24, `.md`: 13, `.py`: 4, `.yml`: 3, `.toml`: 2) | Top 15 fichiers centraux + arêtes | — |
| **Volume texte** | `1 335 230` octets | `≤ 4 000` octets | **−99,7 %** |
| **Tokens estimés (`bytes / 4`)** | `333 808` tokens | `≤ 1 000` tokens | **Ratio ≈ 334x** |
| **Temps de parcours disque** | `1,9 ms` (Python `os.walk` local) | Quelques millisecondes (Rust natif) | Négligeable devant un appel LLM |

> [!NOTE]
> Cette mesure locale compare le volume brut des fichiers source au budget de contexte initial injecté. Elle ne remplace pas la mesure end-to-end des tokens réellement consommés par les runs d'agents dans OpenObserve.

---

## 3. Requêtes OpenObserve pour le suivi avant/après

À exécuter dans OpenObserve (`antigravity_llm_usage`) pour comparer les runs **avant** et **après** injection du graphe de code sur un dépôt cible :

```sql
-- Consommation tokens et taux de cache par agent / modèle
SELECT
  agent_name,
  model,
  COUNT(*) AS calls,
  SUM(input_tokens) AS input_tokens,
  SUM(cache_read_tokens) AS cache_read_tokens,
  SUM(output_tokens) AS output_tokens,
  ROUND(100.0 * SUM(cache_read_tokens) / NULLIF(SUM(input_tokens + cache_read_tokens + output_tokens), 0), 2) AS cache_hit_pct
FROM antigravity_llm_usage
GROUP BY agent_name, model
ORDER BY input_tokens DESC;
```

```sql
-- Suivi ai_code_metrics (si stream actif dans l'environnement)
SELECT
  repo,
  AVG(duration_secs) AS avg_duration_secs,
  AVG(total_tokens) AS avg_total_tokens,
  COUNT(*) AS runs
FROM ai_code_metrics
GROUP BY repo
ORDER BY avg_total_tokens DESC;
```

---

## 4. Vue live synthétique inspirée de Patchbay (`GET /api/agents/live-map`)

Nouvel endpoint protégé par la même politique d'autorisation que `/api/jobs/running` et `/api/jobs/recent` (`is_reports_authorized`) :

- **`summary`** : `total_agents`, `active_jobs`, `recent_completed`, `recent_failed`, `total_tokens_observed`, `total_cache_read_tokens`, `cache_hit_ratio`, `avg_duration_secs`.
- **`nodes[]`** : un nœud par `agent_name` avec `status` (`active` | `idle` | `degraded`), `active_job_id`, `model`, `channel`, `elapsed_secs`, `last_seen`, `runs_count`, `failed_count`, `total_tokens`, `cache_read_tokens`, `issue`.
- **`edges[]`** : arêtes agrégées `channel -> agent` (`kind: "dispatch"`) et `agent -> repo#num` (`kind: "works_on"`), prêtes pour un rendu graphe SVG/Canvas dans le dashboard `Amaraki`.

### Recommandation produit
- **Court terme (livré)** : consommer `GET /api/agents/live-map` depuis le dashboard `Amaraki` ou `Togusa` sans déployer de serveur externe Patchbay.
- **Moyen terme** : injecter `build_code_graph().render_context(4_000)` lors du bootstrap de workspace des agents de code (en priorité `graphify-out/GRAPH_REPORT.md` si présent, sinon `BuiltinAstLite`) et comparer `cache_hit_ratio` et `avg_duration_secs` sur 7 jours dans OpenObserve.
