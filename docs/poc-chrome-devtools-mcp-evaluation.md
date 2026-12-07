# POC — Intégration de `ChromeDevTools/chrome-devtools-mcp` pour la QA frontend automatisée

**Issue :** [JZacharie/Amaraki#65](https://github.com/JZacharie/Amaraki/issues/65)  
**Date :** 2026-12-07  
**Verdict :** **GO (Architecture remote MCP via `supergateway` + `browserless-chrome`)**

---

## 1. Synthèse & Décision d'architecture

| Critère | Résultat observé |
| :--- | :--- |
| **Paquet évalué** | `chrome-devtools-mcp@1.15.0` (transport `stdio` natif uniquement) |
| **Passerelle HTTP/MCP** | `supergateway@4.4.0` avec `--outputTransport streamableHttp --stateful --sessionTimeout 300000` |
| **Navigateur cible** | `browserless-chrome.browserless-chrome.svc.cluster.local:80` (`browserless/chrome:1.61-chrome-stable`, `HeadlessChrome/121.0.6167.85`) via `--browserUrl` |
| **Empreinte pod MCP (`amaraki-qa`)** | **314,95 MiB** RSS courant (**321,79 MiB** pic incluant `npm install` au démarrage), `33,36 s` CPU cumulés |
| **Allowlist Amaraki (`src/k8s.rs`)** | `chrome-devtools-mcp-dev.chrome-devtools-mcp-dev.svc.cluster.local`, `chrome-devtools-mcp-dev.mcp-suite.svc.cluster.local`, `chrome-devtools-mcp.mcp-suite.svc.cluster.local` ajoutés à `DEFAULT_ALLOWED_MCP_HOSTS` |

### Points d'attention techniques découverts en QA
1. **Mode `--stateful` obligatoire sur `supergateway`** : sans `--stateful`, `supergateway` relance un processus enfant `chrome-devtools-mcp` à chaque requête HTTP POST et perd la session navigateur (`pageId` introuvable entre `new_page` et `list_console_messages` / `take_snapshot`).
2. **Résolution DNS dans `browserless-chrome`** : lors du POC dans `amaraki-qa`, `HeadlessChrome/121` dans `browserless-chrome` a retourné `net::ERR_NAME_NOT_RESOLVED` sur `https://jira-prs.p.zacharie.org` (DNS privé) et `http://iris.ai.svc.cluster.local/`, alors que l'accès par IP `ClusterIP` (`http://10.43.134.226/`) a réussi immédiatement. Pour `jira-prs.p.zacharie.org` en dev, prévoir le routage interne (`ClusterIP` / `dnsConfig` / `hostAliases`) sur le déploiement `browserless-chrome` ou le déploiement cible.
3. **Isolation supply-chain (MIOU MCP)** : l'exécution reste côté service distant (`ClusterIP` interne), sans ajouter `chrome-devtools-mcp` à `DEFAULT_ALLOWED_MCP_PACKAGES` pour les Jobs `opencode`/`antigravity`.

---

## 2. Résultats du test QA automatisé dans `amaraki-qa`

Pod de test `qa-amaraki-65-chrome-devtools-mcp` (`node:22-alpine`, `automountServiceAccountToken: false`, `amd64`) connecté à `http://browserless-chrome.browserless-chrome.svc.cluster.local:80` et interrogé en `Streamable HTTP` (`/mcp`) sur `http://10.43.134.226/` (`iris.ai.svc.cluster.local`) :

| Étape MCP | Statut | Résultat observé |
| :--- | :---: | :--- |
| `GET /healthz` | `200` | `ok` |
| `POST /mcp` (`initialize`) | `200` | `chrome_devtools` (`Chrome DevTools MCP server` v`1.15.0`), `mcp-session-id` émis |
| `tools/call` `new_page` | `200` | `2: Iris — Observabilité & Organisation (http://10.43.134.226/) [selected]` |
| `tools/call` `list_console_messages` | `200` | `<no console messages found>` (0 erreur JS) |
| `tools/call` `list_network_requests` | `200` | 4 requêtes `200` (`/`, `/app.js`, `/api/state`, `/favicon.ico`) |
| `tools/call` `take_snapshot` | `200` | Arbre d'accessibilité complet (`uid=1_0 RootWebArea "Iris — Observabilité & Organisation"`) |
| `tools/call` `close_page` | `200` | Onglet fermé proprement (`1: about:blank [selected]`) |

---

## 3. Manifestes ArgoCD prêts pour `JZacharie/jo3` (suivi GitOps)

Le déploiement ArgoCD sur `jo3` vit dans le dépôt séparé `JZacharie/jo3` (non modifié directement par cette PR `Amaraki`). Manifestes validés en `amaraki-qa` à reporter dans `JZacharie/jo3` :

### `Applications/ai/chrome-devtools-mcp-dev.yaml`
```yaml
apiVersion: argoproj.io/v1alpha1
kind: Application
metadata:
  name: chrome-devtools-mcp-dev
  namespace: argocd
  finalizers:
    - resources-finalizer.argocd.argoproj.io
spec:
  project: ai
  source:
    repoURL: https://github.com/JZacharie/jo3.git
    targetRevision: main
    path: values/ai/chrome-devtools-mcp-dev
  destination:
    server: https://kubernetes.default.svc
    namespace: chrome-devtools-mcp-dev
  syncPolicy:
    automated:
      prune: true
      selfHeal: true
    syncOptions:
      - CreateNamespace=true
```

### `values/ai/chrome-devtools-mcp-dev/deployment.yaml`
```yaml
apiVersion: apps/v1
kind: Deployment
metadata:
  name: chrome-devtools-mcp-dev
  labels:
    app.kubernetes.io/name: chrome-devtools-mcp-dev
spec:
  replicas: 1
  selector:
    matchLabels:
      app.kubernetes.io/name: chrome-devtools-mcp-dev
  template:
    metadata:
      labels:
        app.kubernetes.io/name: chrome-devtools-mcp-dev
    spec:
      automountServiceAccountToken: false
      nodeSelector:
        kubernetes.io/arch: amd64
      containers:
        - name: chrome-devtools-mcp
          image: node:22-alpine
          command:
            - /bin/sh
            - -c
            - |
              set -e
              npm install --no-save --prefix /tmp/mcp chrome-devtools-mcp@1.15.0 supergateway@4.4.0
              exec /tmp/mcp/node_modules/.bin/supergateway \
                --stdio "/tmp/mcp/node_modules/.bin/chrome-devtools-mcp --browserUrl http://browserless-chrome.browserless-chrome.svc.cluster.local:80 --no-usage-statistics --no-performance-crux" \
                --outputTransport streamableHttp \
                --stateful \
                --sessionTimeout 300000 \
                --port 8080 \
                --healthEndpoint /healthz
          ports:
            - name: http-mcp
              containerPort: 8080
              protocol: TCP
          readinessProbe:
            httpGet:
              path: /healthz
              port: 8080
            initialDelaySeconds: 15
            periodSeconds: 5
            timeoutSeconds: 3
            failureThreshold: 18
          resources:
            requests:
              cpu: 100m
              memory: 128Mi
            limits:
              cpu: 500m
              memory: 512Mi
---
apiVersion: v1
kind: Service
metadata:
  name: chrome-devtools-mcp-dev
spec:
  type: ClusterIP
  selector:
    app.kubernetes.io/name: chrome-devtools-mcp-dev
  ports:
    - name: http-mcp
      port: 8080
      targetPort: 8080
      protocol: TCP
```
