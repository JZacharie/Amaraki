# POC — Évaluation d'`andrewyng/openworker` (Harness SDK) en dev sur `jo3`

**Issue :** [JZacharie/Amaraki#68](https://github.com/JZacharie/Amaraki/issues/68)  
**Date :** 2026-12-08  
**Verdict :** **ADOPTION HYBRIDE (Patterns de durabilité & gouvernance pour `Amaraki` ; déploiement `dev` prêt pour `JZacharie/jo3`)**

---

## 1. Synthèse & Décision d'architecture

| Critère | Résultat observé |
| :--- | :--- |
| **Cible évaluée** | `andrewyng/openworker` — `@openworkerai/harness-sdk@0.1.0-beta.6` (runtime Rust natif `openworker-harness` embarqué) |
| **Image conteneur validée** | `node:22.14.0-bookworm` (inclut `libssl3` + `ca-certificates` requis par `openworker-harness`) |
| **Passerelle modèle (`Pylos`)** | `https://pylos.p.zacharie.org/v1` (inférence OpenAI-compatible) + `http://pylos.pylos.svc.cluster.local:3000/health` (sonde interne) |
| **Empreinte mémoire (`amaraki-qa`)** | **20,64 MiB** RSS courant (`21 643 264` o), **53,08 MiB** pic (`55 660 544` o) |
| **Durcissement K8s / Kyverno** | `runAsNonRoot: true`, `runAsUser: 1000`, `readOnlyRootFilesystem: true`, `capabilities.drop: ["ALL"]`, `automountServiceAccountToken: false` |
| **Intégration `Amaraki`** | **Ne pas remplacer** l'orchestrateur Rust K8s d'`Amaraki` ; **réutiliser** 3 patterns : checkpointing par curseur, gouvernance `metadata-only`, diagnostics provider typés |

### Points d'attention techniques découverts en QA (`amaraki-qa`)
1. **Dépendance système `libssl3`** : `openworker-harness` (`@openworkerai/harness-runtime-linux-x64`) est lié dynamiquement à `libssl.so.3` et `libcrypto.so.3`. L'image `node:22.14.0-bookworm-slim` échoue au démarrage avec `Harness exited` ; l'image `node:22.14.0-bookworm` résout ce blocage sans build Docker personnalisé.
2. **Permissions strictes sur `stateDir` (`0700`)** : un volume `emptyDir` monté directement à `/state` avec `fsGroup: 1000` hérite de droits groupe (`2775`) rejetés par `openworker-harness`. Créer un sous-répertoire dédié (`/state/openworker`, mode `0700`, détenu par UID `1000`).
3. **HTTPS obligatoire sur `ModelProvider.baseUrl`** : `harness.setModelProvider(...)` rejette toute URL `http://` (y compris `http://pylos.pylos.svc.cluster.local:3000/v1`). Configurer `PYLOS_LLM_BASE_URL=https://pylos.p.zacharie.org/v1` pour l'API OpenAI-compatible et conserver `http://pylos.pylos.svc.cluster.local:3000/health` pour la sonde interne.
4. **Méthode d'arrêt SDK** : à l'exécution (`0.1.0-beta.6`), utiliser `await harness.shutdown()` (la méthode `close()` présente dans `index.d.ts` lève `TypeError: h.close is not a function`).

---

## 2. Résultats de validation QA dans `amaraki-qa`

Déploiement validé `1/1 Running` (`qa-openworker-68-5d67dd588f-p68d9`, 0 restart) sur nœud `amd64` avec durcissement Kyverno complet :

| Endpoint / Action | Statut | Résultat observé |
| :--- | :---: | :--- |
| `GET /healthz` | `200` | `{"status":"ok","sdkVersion":"0.1.0-beta.6","harnessState":"ready","pid":18,"agents":[]}` |
| `GET /api/status` | `200` | `providerConfigured: true`, `agents: ["poc-pylos-agent"]`, `pylos.healthStatus: 200`, `pylos.modelsStatus: 401` (sans clé), `error: null` |
| `POST /api/runs` | `200` | Session durable créée (`s_a3d34a8bab744b6693810d08071de2f7`), `sessionState.status: "idle"`, `compaction.enabled: true` (`triggerTokens: 102400`), `compliance.sinks: []` |
| `GET /` | `200` | Interface HTML d'évaluation (`2544` octets) |
| Logs pod | Propres | `openworker-poc listening on :8080 (sdk=0.1.0-beta.6, harnessPid=18)` — 0 erreur, 0 panic, 0 erreur 5xx |
| Nettoyage QA | OK | `deployment`, `service` et `configmap` `qa-openworker-68*` supprimés de `amaraki-qa` |

---

## 3. Apports potentiels pour `Amaraki`

1. **Journal durable & reprise par curseur (`RunStream.checkpoint()`, `cursor`)** :
   - OpenWorker persiste chaque événement de run derrière un curseur monotone (`at-least-once` après crash).
   - **Application dans `Amaraki`** : enrichir `src/workflow.rs` / `src/orchestrator.rs` pour persister un curseur d'étape par issue afin de reprendre un workflow interrompu sans ré-exécuter les étapes déjà validées.
2. **Gouvernance en 4 paliers & preuve sans fuite (`complianceDeliveryHealth()`, `safetyOptions`)** :
   - Séparation explicite entre plancher dur (*hard floors* non contournables par prompt), approbation graduée, et télémétrie de conformité *metadata-only* (aucun prompt ni payload d'outil).
   - **Application dans `Amaraki`** : compléter les garde-fous existants (`src/gatekeeper.rs`, `src/k8s.rs`) avec un résumé d'audit *metadata-only* exposable dans l'UI `Amaraki`.
3. **Diagnostics provider structurés (`providerDiagnostic`)** :
   - Classification normalisée des erreurs LLM (`category`, `httpStatus`) sans exposer les secrets ou payloads bruts.
   - **Application dans `Amaraki`** : aligner le suivi des erreurs 429/5xx dans `src/quota.rs` sur ce modèle structuré.

---

## 4. Manifestes ArgoCD prêts pour `JZacharie/jo3` (suivi GitOps)

Le déploiement ArgoCD sur `jo3` vit dans le dépôt séparé `JZacharie/jo3` (non modifié directement par cette PR `Amaraki`). Manifestes validés en `amaraki-qa` à reporter dans `JZacharie/jo3` :

### 4.1 `Applications/ai/openworker-dev.yaml`
```yaml
apiVersion: argoproj.io/v1alpha1
kind: Application
metadata:
  name: openworker-dev
  namespace: argocd
  labels:
    argocd.argoproj.io/instance: 1-argo-jo3
    joe3.org/vision: "project"
    joe3.org/delegate: "open-clos"
spec:
  destination:
    namespace: openworker-dev
    server: https://kubernetes.default.svc
  project: ai
  sources:
    - path: values/ai/openworker-dev/manifests
      repoURL: git@github.com:JZacharie/jo3.git
      targetRevision: main
  syncPolicy:
    automated:
      prune: true
      selfHeal: true
    syncOptions:
      - CreateNamespace=true
```

### 4.2 `values/ai/openworker-dev/manifests/external-secret.yaml`
```yaml
apiVersion: external-secrets.io/v1
kind: ExternalSecret
metadata:
  name: openworker-dev-secrets
  namespace: openworker-dev
spec:
  refreshInterval: "1h"
  secretStoreRef:
    name: vault-backend
    kind: ClusterSecretStore
  target:
    name: openworker-dev-secrets
    creationPolicy: Owner
  data:
    - secretKey: pylos-api-key
      remoteRef:
        key: ai/pylos
        property: admin_password
```

### 4.3 `values/ai/openworker-dev/manifests/deployment.yaml`
```yaml
apiVersion: apps/v1
kind: Deployment
metadata:
  name: openworker-dev
  namespace: openworker-dev
  labels:
    app.kubernetes.io/name: openworker-dev
spec:
  replicas: 1
  selector:
    matchLabels:
      app.kubernetes.io/name: openworker-dev
  template:
    metadata:
      labels:
        app.kubernetes.io/name: openworker-dev
    spec:
      automountServiceAccountToken: false
      nodeSelector:
        kubernetes.io/arch: amd64
      securityContext:
        runAsNonRoot: true
        runAsUser: 1000
        runAsGroup: 1000
        fsGroup: 1000
        seccompProfile:
          type: RuntimeDefault
      initContainers:
        - name: install-sdk
          image: node:22.14.0-bookworm
          securityContext:
            runAsUser: 1000
            runAsGroup: 1000
            allowPrivilegeEscalation: false
            readOnlyRootFilesystem: true
            capabilities:
              drop: ["ALL"]
          env:
            - name: HOME
              value: "/tmp"
            - name: npm_config_cache
              value: "/tmp/.npm"
          command:
            - sh
            - -c
            - |
              if [ ! -d /app/node_modules/@openworkerai/harness-sdk ]; then
                cd /app && npm init -y >/dev/null 2>&1 && npm install --no-audit --no-fund @openworkerai/harness-sdk@0.1.0-beta.6
              fi
          resources:
            requests:
              cpu: 100m
              memory: 128Mi
            limits:
              cpu: 500m
              memory: 512Mi
          volumeMounts:
            - name: app
              mountPath: /app
            - name: tmp
              mountPath: /tmp
      containers:
        - name: openworker-dev
          image: node:22.14.0-bookworm
          securityContext:
            runAsUser: 1000
            runAsGroup: 1000
            allowPrivilegeEscalation: false
            readOnlyRootFilesystem: true
            capabilities:
              drop: ["ALL"]
          command: ["node", "/app/server.mjs"]
          env:
            - name: HOME
              value: "/tmp"
            - name: PORT
              value: "8080"
            - name: NODE_PATH
              value: "/app/node_modules"
            - name: OPENWORKER_STATE_DIR
              value: "/state/openworker"
            - name: PYLOS_BASE_URL
              value: "http://pylos.pylos.svc.cluster.local:3000"
            - name: PYLOS_LLM_BASE_URL
              value: "https://pylos.p.zacharie.org/v1"
            - name: PYLOS_MODEL
              value: "gpt-4o-mini"
            - name: PYLOS_API_KEY
              valueFrom:
                secretKeyRef:
                  name: openworker-dev-secrets
                  key: pylos-api-key
                  optional: true
          ports:
            - name: http
              containerPort: 8080
          readinessProbe:
            httpGet:
              path: /healthz
              port: http
            initialDelaySeconds: 5
            periodSeconds: 5
          livenessProbe:
            httpGet:
              path: /healthz
              port: http
            initialDelaySeconds: 10
            periodSeconds: 15
          resources:
            requests:
              cpu: 50m
              memory: 128Mi
            limits:
              cpu: 500m
              memory: 512Mi
          volumeMounts:
            - name: app
              mountPath: /app
            - name: state
              mountPath: /state
            - name: tmp
              mountPath: /tmp
            - name: server-code
              mountPath: /app/server.mjs
              subPath: server.mjs
              readOnly: true
      volumes:
        - name: app
          emptyDir: {}
        - name: state
          emptyDir: {}
        - name: tmp
          emptyDir: {}
        - name: server-code
          configMap:
            name: openworker-dev-app
```

### 4.4 `values/ai/openworker-dev/manifests/service.yaml` & `ingress.yaml`
```yaml
apiVersion: v1
kind: Service
metadata:
  name: openworker-dev
  namespace: openworker-dev
spec:
  type: ClusterIP
  selector:
    app.kubernetes.io/name: openworker-dev
  ports:
    - name: http
      port: 80
      targetPort: 8080
---
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: openworker-dev
  namespace: openworker-dev
  annotations:
    gethomepage.dev/enabled: "true"
    gethomepage.dev/name: "OpenWorker (POC Dev)"
    gethomepage.dev/description: "POC OpenWorker Harness SDK connecté à Pylos"
    gethomepage.dev/group: "AI"
    gethomepage.dev/icon: "mdi-robot-outline"
    gethomepage.dev/ping: "https://openworker-dev.p.zacharie.org/healthz"
spec:
  ingressClassName: traefik
  tls:
    - hosts:
        - openworker-dev.p.zacharie.org
      secretName: tls-zacharie-org
  rules:
    - host: openworker-dev.p.zacharie.org
      http:
        paths:
          - path: /
            pathType: Prefix
            backend:
              service:
                name: openworker-dev
                port:
                  number: 80
```
