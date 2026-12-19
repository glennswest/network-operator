# Changelog

## [Unreleased]
<!-- New unreleased changes go here -->

### 2026-12-18 (#32)
- **docs:** updated the VLAN test prerequisites after stormcentral#1333 added runner permissions; live acceptance still needs the VLAN option on a test machine.

## [v0.5.1] — 2026-12-18

### Fixed
- Hubble metrics and peer Services, and the agent metrics Service, set `ipFamilies` from `serviceNetwork` in order and require both families on dual-stack Networks (#62).

### Changed
- Normalized Rust formatting in the operator and test crates; `make fmt-check` checks both (#63).

## [v0.5.0] — 2026-12-18

### Added
- `NodeDevice` per-node CRD sets BIG TCP GSO/GRO sizes on physical NICs through the node agent. Explicit byte sizes or `auto` use the driver's reported TSO ceiling; unsupported NICs and invalid sizes are refused in per-device status. Both IPv6 and IPv4 limits are set together and read back (#61).

### Documentation
- Removed an unverified requeue interval from the presentation (#59) and an unsupported design conclusion from the November research note (#60).

### 2026-11-24 (#16)
- **test:** #16 closed on the verified plumbing (master's decision): the `test/` image builds, is pushed, runs as a Job, and short exits 0 with five standard skips on stormcos machines (pvetest1 cc9b077f0d, pvetest2 b12b5e1664, at 3c4c2ff). The run against a live operator, and the operator-level checks deferred to it (#9, #12–#15, #19, #44, #45, #47, #48), moved to #57, which waits for a non-stormcos rustkube cluster (#30). No code change.

### 2026-11-23 (#55)
- **test:** the secret scan's one finding (`generic-api-key`, `src/render/lb.rs:314` at 710d328) was a false positive: the Kubernetes kind `"CiliumL2AnnouncementPolicy"` compared inline against `r.api.kind`. The `lb.rs` tests now look objects up with a `by_kind` helper, so no `api… == "<long string>"` line is left; no allowlist entry is needed. No change outside tests.

### 2026-11-21 (#51)
- **fix:** a namespace default that did not land no longer reads as Ready (#51, finding `9a9978e141ed`). The VLAN controller logged a failed `network.storm.io/default-networks` patch and still marked the `defaultFor` VLAN Ready. Now the result is checked against the annotation the apiserver returns: on an error, or if the namespace does not carry the wanted value, the VLAN it should name (and the one it still names, if that exists) gets a `Waiting` reason and stays `Ready=False` until a later pass writes it.

### 2026-11-21 (#50)
- **fix:** the VLAN controller deletes or overwrites only NADs it renders (#50, finding `6719493814e7`): managed-by `network-operator` *and* named for the VLAN its `network.storm.io/vlan` label names. A renamed copy of an operator NAD, or any NAD carrying the VLAN label without both markers, used to be deleted on the next pass.
- **fix:** a VLAN with an allowed namespace that does not exist is `Ready=False` / `Waiting` (`namespace(s) X do not exist yet`) until it does (#50, finding `9eb5fa65fc34`); it used to read Ready with no NAD there.
- **fix:** a node with no readable agent report is listed in `pendingNodes` (`no readable report from its node agent`) and keeps the VLAN `Ready=False` (#50, finding `e7e9492310d5`). Such nodes used to be skipped, so one reporting node made the VLAN Ready. Policy: the agent DaemonSet runs on every node, so every node must report; there is no per-node opt-out.

### 2026-11-21 (#49)
- **fix (security):** a VLAN's named `uplink` must be a NIC or a bond (#49, finding `107fe0bf559c`). The node agent used to accept any port of the bridge by name, so a `VLAN` naming a pod's veth or tap added that VLAN, tagged, to another workload's port and put the pod on it. Such a VLAN is now not placed; the agent reports `uplink <port> on bridge <bridge> is not a NIC or bond` in its node report, so the VLAN shows the node as pending. The automatic (unset) choice was already NICs and bonds only.

### 2026-11-21 (#48)
- **fix:** a ConfigMap-only edit now rolls out Cilium (#48, finding `4337dd4c99d7`). Changing `mtu`, encryption, host routing or `k8sServiceHost` used to update `cilium-config` and leave the agent DaemonSet and `cilium-operator` Deployment templates unchanged, so the running pods kept their startup configuration while the `Network` reported the new generation applied. Both templates now carry the annotation `network.storm.io/config-hash` (a deterministic FNV-1a 64 digest of the rendered `cilium-config` data), and `hubble-relay` carries one of `hubble-relay-config`. Every golden gains the annotation; nothing else in them changes.
- **fix:** `Progressing` stays `RolloutInProgress` while a workload's status reports an older `observedGeneration` than its spec (#48). Before this, the status left from the previous template, with every replica counted as updated, could read as settled right after an apply. If no `observedGeneration` is reported, the counts are taken as they are.

### 2026-11-21
- **build:** the first golden exists (#27): `registry/network-operator:f22c3c982493`, v0.4.0 at 8e18866. `stormcentral component fetch network-operator` returns `network-operator` (12933648 bytes, sha256 `d2b7aecd…62a7`, checked), a static-pie x86-64 binary that reports `network-operator 0.4.0`.
- **docs:** README "How it ships" and the deck: stormcos now carries the golden (stormcos#1475, 82cb0f9: `deploy/image.toml` member, `[[slab.golden]]`, pallet path), `start = false`, VLAN option only; it still never runs the Cilium half. The deck's "Golden: none" line was stale since #18.

### 2026-11-20
- **fix:** a key the render drops from a ConfigMap is now removed from the stored one (#47, finding `32389d356451`). rustkube's apply is a plain merge, so setting `mtu` back to auto, or enabling standalone Envoy (which drops `proxy-prometheus-port`), left the old key in `cilium-config` and in force. After applying a ConfigMap, `apply.rs` reads it back and, if `data`/`binaryData` differ from the render, replaces it with exactly the rendered maps (keeping its metadata and `resourceVersion`, retrying a 409 up to 5 times). Unit tests in `apply.rs` cover both cases.
- **fix:** only the `Network` named `cluster` is reconciled (#46, finding `067b10625fd1`). Every `Network` CR used to render, apply and own the same fixed `kube-system` Cilium objects, so a second one fought the first on every requeue and deleting either garbage-collected the shared install. Any other `Network` now gets `Degraded=True` / `Available=False` / `Progressing=False` with reason `NotTheClusterNetwork` and nothing else; its status is rewritten only when it changes.

### 2026-11-18
- **feat:** IPv6 and dual-stack (#45). `clusterNetwork` takes IPv4 and/or IPv6 CIDRs; the families present set `enable-ipv4`/`enable-ipv6` and `enable-ipv4-masquerade`/`enable-ipv6-masquerade`, and `serviceNetwork` must cover the same families. New `spec.cilium.ipam.clusterPoolIPv6MaskSize` (default 120; longer than each IPv6 pool prefix, at most 16 bits more). cluster-pool renders `cluster-pool-ipv6-cidr`/`-mask-size`, native routing `ipv6-native-routing-cidr`, and the BGP peer config adds the `ipv6` family when pods or LB pools have IPv6. New `dual-stack` golden (native mode); IPv4-only renders are unchanged.
- **fix:** an IPv6 CIDR in `clusterNetwork` was written into `cluster-pool-ipv4-cidr` / `ipv4-native-routing-cidr` and then failed the IPv4 node-mask check; each family now goes to its own keys and mask (#45).
- **feat:** `spec.cilium.encryption.type: ipsec` is back (#44), now with its keyfile managed. `src/ipsec.rs` creates `kube-system/cilium-ipsec-keys` if absent (random AES-GCM-128 key, `3+ rfc4106(gcm(aes)) … 128`, never overwrites an existing one), rotates it when the `Network` annotation `network.storm.io/ipsec-key-rotation` changes (next SPI, wrapping 15 -> 1; not twice inside the 5 m key-rotation window), and deletes it, if it made it, when encryption leaves `ipsec`. The render sets `enable-ipsec`, `ipsec-key-file`, `enable-ipsec-key-watcher`, `ipsec-key-rotation-duration`, `enable-ipsec-encrypted-overlay` and mounts the Secret into the agent at `/etc/ipsec`. New `ipsec` golden; a test pins that IPsec changes only `cilium-config` and the agent DaemonSet.
- **BREAKING:** `spec.cilium.encryption.type` no longer accepts `ipsec` (#43). It was always refused at validation; now it is not in the CRD enum at all. IPsec is tracked as #44, IPv6/dual-stack as #45. Comments in `render/config.rs` no longer promise dual-stack.

### 2026-11-14
- **docs:** README OCI-archive example pointed at v0.4.0, which has no release asset; now v0.2.4, the newest archive. VLAN pool gap cross-referenced to #41. CLAUDE.md Status rewritten for v0.4.0 (VLAN layer, golden, standalone). Refreshed against `git log --since=2026-11-07`; src/ otherwise matches README.

## [v0.4.0] — 2026-11-10

### Added
- The VLAN layer (#32): `VLAN` CR, `run --controllers vlan` (NADs per
  allowed namespace, namespace default, status), the `node-agent`
  DaemonSet (raw rtnetlink, tagged entries on the bridge's uplinks),
  `deploy/vlan.yaml`, `deploy/stormcos/vlan.yaml` (#27), `crdgen vlan`.
- `/healthz`, `/readyz`, `/metrics` on `--health-addr` (#15).
- The `Network` CRD is created or updated on start, stamped with the
  operator version, never over a newer one (#13).
- Test container: the `drift-heal` (#19) and `vlan` (#32) suites,
  `test/requires.toml`.

### Fixed
- Turning Envoy off deletes its four objects (#12).
- Test container: finds its own pod when `HOSTNAME` is the container's
  name, or when the pod has no `podIP` (#16).

### Changed
- `Available` also requires Envoy ready, Cilium CRDs Established and a
  `CiliumNode` per ready agent (#14).
- Release profile: thin LTO, one codegen unit, debuginfo stripped (#7).

### Documentation
- Standalone decision (#30), stormlb router-only (#22), the golden (#27).

The dated entries below are the detail, from v0.3.0 to v0.4.0.

### 2026-11-10
- **feat:** `deploy/stormcos/vlan.yaml` (#27): the VLAN layer as stormcos
  runs its optional operators, from the carried golden (`image:
  network-operator`, `/usr/sbin/network-operator`, namespace
  `network-operator`), for a stormoptions catalog entry. `tests/deploy.rs`
  fails the build if anything in it would run the Cilium controller (#30),
  if it drifts from `deploy/vlan.yaml`'s objects and RBAC, or if a
  `localhost/` image tag is not the crate version.
- **docs:** README "How it ships": network-operator is a stormcentral
  component (kind `service`, `start = false`, carried and never booted).
- **fix:** test container (#16): the re-runs at 831dbc1 (da5f3a7683 pvetest1,
  dee20f8038 pvetest2) still could not find their own pod: the container's
  source address (10.0.1.225, 10.173.45.138) was not its pod's `podIP`. The
  run's namespace holds only the Job's pod, so the suite now takes the sole
  candidate when no address matches, prints both addresses as evidence, and
  names every pod's `podIP` when it still cannot choose.
- **feat:** the VLAN layer (#32, decided 1a + 2a): a cluster-scoped `VLAN`
  CR (`vlans.network.storm.io`, `src/vlan/`) with ID, bridge, uplink, MTU,
  allowed namespaces, `defaultFor` and an address type (`none`, `dhcp`,
  `static`). `run --controllers vlan` runs only the VLAN controller (the
  Cilium controller never starts and the `Network` CRD is not registered,
  so it may run on stormcos, #30); it renders one Multus
  NetworkAttachmentDefinition per allowed namespace (the `bridge` plugin
  with `vlan` and `preserveDefaultVlan: false`), writes the namespace
  default (`network.storm.io/default-networks`), reaps NADs and defaults no
  VLAN wants, and reports NADs, nodes, pending nodes and pods in
  `VLAN.status`. One ID per bridge and one default per namespace, oldest
  wins.
- **feat:** `node-agent`, the VLAN node agent (DaemonSet): over raw
  rtnetlink it turns `vlan_filtering` on on its one bridge and adds each
  VLAN tagged on the uplink ports (NICs and bonds), removing only entries it
  added; VLAN 1 is never touched. Reports on its node
  (`network.storm.io/vlan-agent`).
- **feat:** `deploy/vlan.yaml` (controller, agent, narrow RBAC),
  `deploy/crds/network.storm.io_vlans.yaml`, `make deploy-vlan`,
  `examples/vlan.yaml`; `crdgen vlan`.
- **feat:** test container: the `vlan` suite (100 VLANs on a node, isolation
  between two VLANs in one subnet, namespace default, delete), declared
  disruptive in `test/requires.toml`; workloads answer
  `GET /connect/<ip>:<port>` by probing from inside their pod.
- **refactor:** status writes and CRD registration are shared by both CRs
  (`status::write_status`, `register::ensure`).

### 2026-11-07
- **docs:** documentation refreshed from the code for 2026-10-16..11-07: `src/` did not change in the window; the changes (test pod discovery, `POD_NAME`, drift-heal, `requires.toml`, standalone decision #30) were verified present in README, `test/README.md`, the deck and CLAUDE.md; open doc gaps point to issues #31, #28, #29, #34.
- **fix:** test container (#16): the first on-cluster run (3eb33d06aa,
  pvetest2) failed every test with "no pod \"test\"". rustkube-node sets
  `HOSTNAME` to the container's name, not the pod's (rustkube-node#320).
  The suite now finds its own pod by its address when the name finds
  nothing, and workloads answer with `POD_NAME` (downward API), so replicas
  can be told apart.
- **docs:** network-operator stays standalone (#30, owner's decision
  2026-10-09): it does not replace stormcos's static Cilium manifests
  (stormcos's networking moves to flowsdn). README "How it ships" and
  "Relationship", and the deck, say so; the "do not deploy on a stormcos
  node" warning is permanent.

### 2026-10-10
- **feat:** test container: `drift-heal`, an opt-in disruptive suite (#19,
  owner's option 1). It flips `debug` in `kube-system/cilium-config` and
  orphan-deletes `DaemonSet/cilium`, and passes when the operator puts both
  back (the DaemonSet recreated and Ready everywhere) within 150 s; a drift
  that does not heal is put back by the test from its snapshot. Declared in
  the new `test/requires.toml` (`budget_secs = 600`, `kube_system_writes`);
  the runner side is stormcentral#501, until which its writes are refused
  and it reports could-not-run.
- **feat:** `test/requires.toml` declares the suites' `cluster_read`
  (networks; nodes for medium/long), now that stormcentral grants it (#55).

### 2026-10-06
- **docs:** #19 narrowed to an owner decision between a disruptive kube-system test class and unit-only coverage (stormcos_qa#14 rules out qa-runner); labelled `needs-owner`.
- **build:** `[profile.release]` completed (#7): `opt-level = 3`,
  `codegen-units = 1` and `strip = "debuginfo"` join `lto = "thin"`, so the
  release binary no longer ships debuginfo; symbols stay, so panics from the
  reconcile loop still name their functions.
- **feat:** the operator serves `/healthz`, `/readyz` and `/metrics` (#15) on
  `--health-addr` / `HEALTH_ADDR` (default `0.0.0.0:9446`, host network):
  reconcile passes by result, failures by reason, last success time and
  duration, build info. `deploy/operator.yaml` gains liveness and readiness
  probes. `src/metrics.rs`; README "Ports, health, metrics" and the deck
  updated. The validating-webhook half of #15 is split to decision #24.
- **docs:** stormlb is no longer described as the apiserver VIP (#22): what
  ships is its L7 router only (registry config `[router]` alone); the VIP
  half is unshipped. README "where it sits" and the deck corrected.
- **fix:** turning `spec.cilium.envoy.enabled` off now deletes the
  `cilium-envoy` ServiceAccount, ConfigMap, DaemonSet and Service (#12);
  they joined `render::reapable`. README reconcile-loop step 4 lists
  everything that is reaped.
- **feat:** the operator updates the `Network` CRD on start (#13) instead of
  create-if-absent: replaced (GET + PUT, exact schema) when its spec or the
  new `network.storm.io/operator-version` stamp differs; a CRD stamped by a
  newer operator is left alone so a rollback cannot strip fields.
  `src/register.rs`; `crdgen` and `deploy/crds/` carry the stamp, and a unit
  test fails if `deploy/crds/` is stale.
- **feat:** health rollup (#14): `Available` now also requires the
  `cilium-envoy` DaemonSet ready when Envoy is enabled (`EnvoyNotReady`),
  every `cilium.io` CRD `Established` (`CiliumCRDsNotEstablished`, also
  `Progressing=WaitingForCiliumCRDs`), and a `CiliumNode` for every node with
  a ready agent (`CiliumNodesMissing`). Envoy pods join the crash-loop check
  and the rollout in `Progressing`. README health table and deck updated.
- **docs:** CLAUDE.md #9 done; README notes v0.3.0 has no release assets
  (#18); deck test count 114.

## [v0.3.0] — 2026-10-06

### Breaking
- Cilium images are pinned by digest (`src/pins.rs`, from stormcos-cilium
  `pinned.txt`, linux/amd64). A `spec.cilium.version` with no pin is
  rejected unless `spec.cilium.images` names each needed image by digest; a
  tag there is rejected. Default Cilium moves from 1.19.6 (unpinned) to
  1.20.2. (#9)

### Added
- `spec.cilium.hubble.enabled` (default on): Hubble relay, `hubble-peer`,
  `hubble-metrics`, reaped when off. (#9)
- `cilium-secrets` namespace + TLS-interception RBAC, ztunnel RBAC,
  `Service/cilium-agent`, metrics ports and keys; the agent shaped like the
  1.20.2 chart. (#9)
- `tests/parity.rs`: the render against a verbatim copy of stormcos's Cilium
  manifests. (#9)
- `test/`: on-cluster short/medium/long suites (#16).

### Fixed
- The agent no longer claims host port 9964 beside a standalone
  `cilium-envoy`. (#9)

### Documentation
- README/deck rewritten from the code (#10, #11); stormcos does not ship
  this operator (#21); parity, pins and remaining gaps documented (#9).

### Detail, by date

### 2026-10-06 (#9 render parity with stormcos)
- **BREAKING:** images are pinned by digest. `spec.cilium.version` resolves
  through `src/pins.rs` (linux/amd64 digests copied from stormcos-cilium
  `pinned.txt`) and a version with no pin is rejected unless
  `spec.cilium.images.{agent,operator,hubbleRelay}` name each needed image
  by digest. A tag in `images` is rejected. The default Cilium is now
  **1.20.2** (was 1.19.6, which has no pin). `cilium-envoy` stays a tag
  pending #20.
- **feat:** `spec.cilium.hubble.enabled` (default `true`): Hubble server keys
  in `cilium-config`, `Service/hubble-peer`, `Service/hubble-metrics`,
  `ConfigMap/hubble-relay-config` and `Deployment/hubble-relay` (stormcos's
  host-networked, unix-socket shape). All reaped when turned off.
- **feat:** `Namespace/cilium-secrets` with the agent's and operator's
  TLS-interception Roles/RoleBindings and the `policy-secrets-*` keys; the
  1.20 `cilium-operator-ztunnel` Role/RoleBinding; headless
  `Service/cilium-agent` for the embedded proxy's metrics; agent/operator
  metrics keys and named host ports.
- **feat:** agent shaped like the 1.20.2 chart: named ports, the
  `cilium-netns` mount, `WRITE_CNI_CONF_WHEN_READY` on `clean-cilium-state`.
- **fix:** the agent does not declare the proxy-metrics host port (9964)
  while `cilium-envoy` runs standalone and binds it; `Service/cilium-agent`
  is rendered only for the embedded proxy and reaped otherwise.
- **test:** `tests/parity.rs` checks the default render against a verbatim
  copy of stormcos's Cilium manifests (`tests/fixtures/stormcos/`, stormcos
  3dcf6d6): the same 23 objects (the issue said 18; stormcos has grown),
  the same image digests, and `cilium-config` agreeing on every shared key
  bar three with stated reasons.
- **docs:** README (rendered objects, fields, ports, parity, known gaps),
  deck and examples updated. `k8sServiceHost` at reconcile time split out
  as owner decision #23.

### 2026-10-06
- **docs:** #19 narrowed to an owner decision between a disruptive kube-system test class and unit-only coverage (stormcos_qa#14 rules out qa-runner); labelled `needs-owner`.
- **docs:** README, deck and CLAUDE.md no longer say stormcos ships or
  preloads network-operator (#21). Verified against stormcos: no
  network-operator in `deploy/image.toml`, `stormcos-compose` deleted,
  `editions/kubernetes.toml` is the pre-pivot plan, and the image runs Cilium
  from static manifests (stormcos-cilium's render, v1.20.2). README now warns
  that those manifests own the same `kube-system` objects the operator
  renders, so the operator must not be deployed on a stormcos node. The
  edition-vs-repo pin table is reduced to this repo vs stormcos-cilium.

### 2026-09-29
- **docs:** CLAUDE.md — comment mining filed owner decision #20 (standalone cilium-envoy support and tag pin); #18/#19/#20 labelled `needs-owner`.

### 2026-09-28
- **docs:** CLAUDE.md — the image-push fault is fixed in stormblock-registry v0.24.1; the cilium-envoy preload mismatch is filed as stormcos#153.
- **docs:** CLAUDE.md #16 blocker updated — C2NR0Q2's registry answers again; the next known fault is the image push (stormcentral#56).

### 2026-09-27 (docs refresh, second pass)
- **docs:** re-verified README, `test/README.md`, the deck and CLAUDE.md
  against the code (operator unchanged since v0.2.4; `test/` unchanged since
  2a1232c). Nothing the docs promise is missing beyond #12–#15 and #9.
- **docs:** `test/README.md` documents the container's environment
  (`STORM_API`, `STORM_NAMESPACE`, `STORM_RUN_ID`, `STORM_SUITE`,
  `STORM_TIMEOUT` and their defaults, from `test/src/env.rs`) and long's 8 h
  default budget.
- **docs:** README, deck and CLAUDE.md link the must-gather network collector
  (stormcos_qa#22, from #8) and note that stormcos-cilium pins no
  `cilium-envoy` image (#9).

### 2026-09-27 (docs refresh)
- **docs:** re-verified README, `test/README.md`, the deck and CLAUDE.md
  against the code (operator unchanged since v0.2.4). README lists the
  `make build` and `make deploy` targets; the test-run status now names the
  current blocker (C2NR0Q2's node registry, stormcos#135 / stormcentral#71)
  and says the stormcentral#56 fix is not yet exercised.
- **chore:** `.gitignore` covers `tmp/` (session scratch files)
- **docs:** README "How it ships" now tabulates the three disagreeing pin
  sources (this repo 1.19.6 / `localhost/…:0.2.4`, the stormcos edition
  1.20.1 / `ghcr…:0.2.3`, stormcos-cilium 1.20.2 by digest) with their issues
  (#9, stormcos#79, stormcos#133), and links the golden decision (#18).
- **docs:** README, `test/README.md` and CLAUDE.md say the `test/` suites have
  not yet run on a cluster (stormcentral#56) and that drift-heal is untested
  on a live cluster (#19); stormcentral added to the relationships.
- **docs:** deck status/planned slides updated to the same pins and
  decisions; CLAUDE.md open issues carry their priorities.

### 2026-09-27 (#16)
- **test:** `test/` — the on-cluster test container per stormcentral's test
  standard: one static scratch image, `/test short|medium|long`, JSON-lines
  results, exit 0/1/2, everything in the run's namespace under
  `storm.io/test-run`. short: Network status, pod IP in the pod CIDR,
  pod→pod, ClusterIP Service. medium: + `status.applied*` baseline (checked
  with the operator's own `resolve_network`/`applied_from`), Service
  scale-out and backend loss, NetworkPolicy deny/allow, cross-node,
  LoadBalancer IPAM, CiliumEndpoint cleanup. long: overnight waves sized from
  node capacity, per-wave ready/reach/drain numbers and residue, trend
  failing on slowdown or leftovers. The image is also its own workload
  (`/test workload serve`).
- **docs:** README, CLAUDE.md, deck and `test/README.md` describe the suites;
  cluster-scoped read for test runs filed as stormcentral#55.

### 2026-09-27
- **docs:** `docs/presentation.md`, a 11-slide Marp deck of purpose and
  functionality (#11): problem, place in stormcos (per `stormcentral check`),
  architecture, modes, features, interfaces, shipping, planned work, status.
  Linked from the README. Missing stormcos → network-operator edge in
  stormcentral's graph filed as stormcentral#52.

### 2026-09-24
- **docs:** README rewritten from the code (#10): what it renders and in what
  order, every `Network` field with its default, the mode table, the
  reconcile loop and health rules, CLI flags/env, rendered ports, build via
  `sc-build`, how it ships (OCI archive, rpm/deb, no golden), and a Known gaps
  section replacing claims the code does not meet (validating webhook,
  CiliumNode/CRD health, per-version templates, Geneve).
- **docs:** CHANGELOG.md created; CLAUDE.md carries version, work plan and status.
- **docs:** `render::reapable` doc notes the `cilium-envoy` objects are not reaped; gaps filed as #12–#15.

## [v0.2.4] — 2026-09

Releases up to v0.2.4 predate this changelog; see `git log`.
