# Kubernetes for Services DevTools

Kubernetes service module for **Services DevTools 4.1.0+**: one WASM module, SDK ABI 2,
host `kubernetes` driver 1. No `kubectl` is needed; the host reads the kubeconfig.

Runs kubectl-style reads and writes (`get`, `logs`, `describe`, `apply`, `rollout`…) with discovery-driven completion. The Agent skill `module-kubernetes` documents the sections.

- Export/Import: Transfer turns a check into a multi-line `kubectl` command (objects in a quoted heredoc) and reads one back; `Limit` and client-only `#options` are not exported.
