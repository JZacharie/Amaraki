# Support et Vérification des Clés SSH OpenSSH Ed25519

**Issue :** [JZacharie/Amaraki#54](https://github.com/JZacharie/Amaraki/issues/54)  
**Date :** 2026-12-06

---

## 1. Contexte

Les anciennes clés SSH au format **RSA / PEM legacy** (`BEGIN RSA PRIVATE KEY`, SHA-1 `ssh-rsa`) sont dépréciées et rejetées par défaut sur les clients/serveurs OpenSSH récents (8.8+ / 9.x), GitHub, ArgoCD et les images conteneurs modernes.

Standard imposé sur l'ensemble de la Section 9 (`jo3` & `Amaraki`) :
- **Algorithme** : `Ed25519`
- **Format de clé privée** : OpenSSH (`-----BEGIN OPENSSH PRIVATE KEY-----`) <!-- secret-guard:ignore -->

---

## 2. Génération et vérification standard

```bash
# Génération d'une nouvelle clé Ed25519 (format OpenSSH, 100 rounds KDF)
ssh-keygen -t ed25519 -a 100 -C "<service-ou-usage>@jo3" -f id_ed25519

# Vérification du format privé OpenSSH
head -n 1 id_ed25519
# Attendu : -----BEGIN OPENSSH PRIVATE KEY-----  # secret-guard:ignore

# Vérification de l'empreinte publique
ssh-keygen -l -f id_ed25519.pub
# Attendu : 256 SHA256:... (ED25519)
```

> **Sécurité :** Ne jamais committer de clé privée (`id_ed25519`, `id_rsa`, `*.pem`, `*.key`). `.github/scripts/secret_guard.py` et `.gitleaks.toml` bloquent tout ajout en clair.

---

## 3. Audit du dépôt `Amaraki`

| Composant | État | Détails |
| --- | --- | --- |
| `Dockerfile` | Conforme | Image runtime `debian:trixie-slim` (orchestrateur `amaraki`, aucune clé SSH embarquée). |
| `src/k8s.rs` (Jobs `opencode` / `antigravity-cli`) | Durci | Authentification HTTPS par défaut (`GITHUB_TOKEN` + `gh auth setup-git` + `~/.git-credentials`), et **support natif SSH Ed25519** lorsque `SSH_PRIVATE_KEY` ou `~/.ssh/id_ed25519` est présent. |
| Templates / Config GitOps | Conforme | Aucune référence à `id_rsa` dans `Amaraki` (hors règle d'interdiction dans `.github/scripts/secret_guard.py`). |
| `README.md` | Mis à jour | Référence vers cette documentation sécurité Git/SSH. |

---

## 4. Fonctionnement dans les Jobs `Amaraki` (`src/k8s.rs`)

Le script de bootstrap (`build_agent_bootstrap_script`) exécuté par les Pods `opencode` et `antigravity-cli` applique les contrôles suivants dès que `SSH_PRIVATE_KEY` est défini ou qu'un Secret est monté sur `~/.ssh/id_ed25519` :

1. **Permissions strictes** : `chmod 700 ~/.ssh` et `chmod 600 ~/.ssh/id_ed25519`.
2. **Validation du format OpenSSH** : rejet explicite de toute clé au format legacy RSA/PEM (`BEGIN RSA PRIVATE KEY`, etc.) ; seule l'en-tête OpenSSH Ed25519 est acceptée.
3. **Traçabilité sans fuite** : affichage de l'empreinte publique via `ssh-keygen -l -f ~/.ssh/id_ed25519` (`256 SHA256:... (ED25519)`), et masquage de `SSH_PRIVATE_KEY` dans l'audit d'environnement (`*_KEY`).
4. **Vérification `known_hosts` épinglée** :
   - Prise en charge de `SSH_KNOWN_HOSTS` si fourni.
   - Épinglage de la clé hôte officielle GitHub `ssh-ed25519` (`github.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl`).
   - Activation de `GIT_SSH_COMMAND` et `git config --global core.sshCommand` avec `-i ~/.ssh/id_ed25519 -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o UserKnownHostsFile=~/.ssh/known_hosts`.

---

## 5. Validation & Tests

- **Tests unitaires Rust (`src/k8s.rs`)** :
  - `test_bootstrap_script_configures_ssh_ed25519_and_known_hosts` : vérifie la présence du support `id_ed25519`, l'épinglage `github.com ssh-ed25519`, `StrictHostKeyChecking=yes`, `IdentitiesOnly=yes` et l'absence de `id_rsa`.
  - `test_ssh_ed25519_keygen_validation_and_legacy_rsa_rejection` : génère une vraie clé `ssh-keygen -t ed25519`, vérifie le rejet d'une clé legacy RSA PEM, valide l'écriture `0600` d'une clé OpenSSH Ed25519 et la configuration `known_hosts`.
- **Test de bout en bout (clone/push & `known_hosts`)** : validé avec `ssh-keygen -t ed25519`, `ssh-keyscan -t ed25519 github.com`, et opération `git clone` / `git push` avec `core.sshCommand` pointant sur `id_ed25519` et `StrictHostKeyChecking=yes`.
