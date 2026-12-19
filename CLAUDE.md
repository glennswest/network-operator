# network-operator

Rust operator that owns the Cilium CNI lifecycle from a single `Network` CR.
The design and the mode table live in README.md — read it before changing
`src/modes.rs`, because that file *is* the mode table.

## Commands

- Build: `cargo build`
- Test: `cargo test` (pure unit + golden tests; no cluster needed)
- Lint: `cargo clippy --all-targets -- -D warnings`
- Regenerate the CRD after editing `src/crd.rs`: `make crds`
  (writes `deploy/crds/network.storm.io_networks.yaml` and
  `network.storm.io_vlans.yaml` — never hand-edit them; no local cargo, so
  under sc-build print them: `cargo run -q --bin crdgen -- vlan`)
- Accept an intended render change: `make golden`, then review the diff
- Render without a cluster: `make dry-run FILE=examples/network-bgp.yaml`
- On-cluster test container (`test/`, its own workspace + Cargo.lock):
  `sc-build 'cd test && cargo test --locked && cargo clippy --locked --all-targets -- -D warnings'`;
  image = `test/build.sh` then `podman build -f test/Containerfile .`;
  run = `stormcentral test run network-operator short|medium|long --url http://stormcentral.g8.lo`.
  What each suite checks: `test/README.md`.

## Layout

Docs: `README.md` (the reference), `docs/presentation.md` (Marp deck; check the fit with `sc-build deploy/check-slides.sh`), `CHANGELOG.md`.

The pipeline is `crd -> modes -> render -> apply`, and everything before
`apply` is a pure function. That is what lets the whole install be tested off
-cluster, so keep it that way — no client calls in `modes.rs` or `render/`.

- `src/crd.rs` — the `Network` wire types. Serde's camelCase mangles acronyms,
  so `clusterPoolIPv4MaskSize` and `localASN` carry explicit `rename`s; a
  golden test guards them.
- `src/modes.rs` — mode defaults + validation -> `EffectiveConfig`. All policy
  lives here. Unimplemented features (ipsec, standalone envoy) are *rejected*
  here rather than half-rendered.
- `src/pins.rs` — Cilium version -> linux/amd64 image digests, copied from
  stormcos-cilium `pinned.txt`. Images are never tags (envoy aside, #20).
- `src/render/` — `EffectiveConfig` -> objects, in apply order. `config.rs` is
  the load-bearing one: it is where a mode becomes Cilium behaviour.
  `services.rs` and `hubble.rs` hold the conditional Services and relay.
- `tests/parity.rs` + `tests/fixtures/stormcos/` — the render against a
  verbatim copy of stormcos's Cilium manifests (#9). Refresh both, and
  `pins.rs`, when stormcos-cilium moves its pin.
- `src/register.rs` — the Network CRD: created, or replaced on upgrade,
  stamped with the operator version; never over a newer stamp (#13).
- `src/apply.rs` — server-side apply, with the rustkube fallbacks.
- `src/health.rs` — `observe` reads, `conditions` decides. Keep `conditions`
  pure.
- `src/immutable.rs` — the CNO-style immutability check, against
  `status.applied*`.
- `src/controller.rs` — the reconcile loop and the object watches that make
  drift self-heal.
- `src/vlan/` — the VLAN layer (#32), independent of the Cilium pipeline:
  `crd.rs` (the `VLAN` CR), `mod.rs` (pure: `accept` = validation + conflict
  rules shared by controller and agent, `plan`, `status`), `controller.rs`
  (whole-set pass on VLAN/namespace change + 20 s), `agent.rs` (node agent:
  pure `actions`/`owned_after`/`present`, then netlink), `netlink.rs` (raw
  rtnetlink message build/parse + the socket). `run --controllers vlan`
  runs it alone (the only thing allowed on stormcos); `deploy/vlan.yaml`.
- `src/device.rs` — `NodeDevice` CRD and the NIC BIG TCP pass (#61). The
  existing node agent applies it on each pass through `src/vlan/netlink.rs`;
  `NodeDevice.status.devices` records per-NIC success or refusal.

## Invariants (do not weaken)

- The VLAN node agent removes **only entries it added** (`owned` in its node
  annotation), never touches VLAN 1, never turns `vlan_filtering` off, and
  never creates/enslaves/re-addresses a link. NADs keep
  `preserveDefaultVlan: false` (else a pod's port joins the node's LAN).

- The DaemonSet/Deployment **selectors must not depend on the spec**. They are
  immutable server-side; deriving them from config makes any change unappliable.
- `k8sServiceHost` is required. With kube-proxy replacement there is no Service
  route to the apiserver until Cilium is up, so the agent must be told where it
  is or the cluster cannot bootstrap. (Whether rustkube-node's per-node
  injection may replace it is owner decision #23 — until then, keep it.)
- No image is pulled by tag: every Cilium image resolves to a digest
  (`src/pins.rs` or an explicit `images` digest).
- The Cilium CRs (`cilium.io/*`) are applied **last** and a missing CRD is
  deferred, not failed — `cilium-operator` installs those CRDs itself, so on a
  fresh install they legitimately do not exist yet.
- Immutability is checked against `status.applied*`, and a failed reconcile must
  **not** update `applied*` — moving the baseline on failure would let a rejected
  change slip in on the next pass.
- Turning a feature off must delete its objects (`render::reapable`), not orphan
  them. A stale `CiliumBGPClusterConfig` keeps advertising.

## rustkube compat (the control plane is rustkube, not upstream)

rustkube implements `application/apply-patch+yaml` as a plain merge with **no
field-ownership tracking**. Our fields are still restored on drift; fields added
by someone else survive rather than being pruned. Drift-heal, not drift-purge.
Older builds reject PATCH outright (rustkube#23), so `apply.rs` falls back to
create/replace and `status.rs` walks patch `/status` -> PUT `/status` -> whole-
object PUT.

## Version

`0.5.1` (tag `v0.5.1`). Version locations, all must match: `Cargo.toml`,
the network-operator package in `Cargo.lock`, `deploy/operator.yaml` and
`deploy/vlan.yaml` (image tags, twice in the latter), the three CRD stamps
in `deploy/crds/`, and the current version in `README.md`.
`Cargo.lock` is committed (the image builds `--locked`). A version bump
also needs `make crds` (the CRD carries the version stamp; a unit test fails
until `deploy/crds/` matches).

## Work plan

- [x] #10 docs from the code — README rewritten from the source, CHANGELOG.md
      created, module docs checked. Gaps filed: #12 (envoy not reaped), #13
      (CRD never updated), #14 (health rollup), #15 (no health/metrics
      endpoint, no webhook). Cross-component pin mismatches reported on
      stormcos#65.
- [x] #11 presentation — `docs/presentation.md` (Marp, 11 slides), drawn
      from README; "where it sits" from `stormcentral check` (missing
      stormcos edge filed as stormcentral#52). Keep it in step with README.
- [x] #21 (2026-10-06) docs no longer claim stormcos ships/preloads
      network-operator; verified false against stormcos 3dcf6d6 (compose
      crate gone, edition marked pre-pivot, image.toml has no member, Cilium
      ships as static manifests `deploy/manifests/10…75` with the same
      kube-system names we render). README/deck/CLAUDE.md fixed (5e70545),
      conflict warning added, sc-build rc=0; premise change posted on #18
      and stormcentral#52.
- [x] #9 (2026-10-06, v0.3.0) render parity with stormcos's Cilium manifests:
      the default render is stormcos's 23 objects (not 18 — it grew), same
      digests, `cilium-config` agrees on all 51 shared keys bar 3 with reasons
      (`tests/parity.rs`). Digest pins (`src/pins.rs`), Hubble switch, TLS/
      ztunnel RBAC, 1.20.2 agent shape. Found + fixed: agent and standalone
      envoy both claimed host port 9964. Split out: k8sServiceHost -> #23
      (needs-owner). v0.3.0 tagged; no release assets (no build path keeps
      them; pending #18).
- [x] #14 (2026-10-06) health rollup: `Available` gains `EnvoyNotReady`
      (cilium-envoy DS when enabled), `CiliumCRDsNotEstablished` (cilium.io
      CRDs with Established!=True; rustkube sets it), `CiliumNodesMissing`
      (a node with a ready agent pod and no CiliumNode). Envoy pods join the
      crash-loop check. 9 new unit tests in health.rs; sc-build rc=0 (123 tests). Not yet
      seen on a cluster (needs #16's runs).
- [x] #13 (2026-10-06) CRD self-update: `src/register.rs` replaces (GET ->
      PUT with resourceVersion; exact schema, since rustkube's apply is a
      merge that would never drop a removed field) the Network CRD when its
      spec or `network.storm.io/operator-version` stamp differs; an older
      operator never overwrites a CRD stamped newer. 8 unit tests incl. a
      stale-`deploy/crds/` guard; sc-build rc=0 (131 tests, clippy clean).
      Not yet run on a cluster.
- [x] #12 (2026-10-06) reap envoy: `envoy::all` (the four objects
      regardless of `cfg.envoy`) joins `render::reapable`; test that
      envoy-off reaps SA/ConfigMap/DaemonSet/Service and envoy-on reaps none.
      sc-build rc=0 (132 tests, clippy clean).
- [x] #22 (2026-10-06) docs: stormlb ships router-only (registry config is
      `[router]` alone, stormcos build-goldens writes only the router; its
      VIP half is unshipped). README "where it sits" + deck fixed (12bc5a5);
      sc-build rc=0 (build, test, clippy).
- [x] #15 (2026-10-06) health/metrics listener: `src/metrics.rs`
      (`/healthz`, `/readyz`, `/metrics`: reconciles by result, errors by
      reason, last success/duration, build info) on `--health-addr` /
      `HEALTH_ADDR` (default `0.0.0.0:9446`, host network, clear of Cilium's
      ports); liveness/readiness probes in `deploy/operator.yaml`. 7 unit
      tests incl. a real TCP round-trip; sc-build rc=0 at a4c4ad9 (139 tests,
      clippy clean) and `test/` at dca0b38 (25 tests, clippy). Not yet run on
      a cluster. Webhook half split to decision #24 (needs-owner: cert
      source, reachability before the CNI, failurePolicy).
- [x] #7 (2026-10-06) release profile: opt-level 3, thin LTO, codegen-units 1,
      strip = "debuginfo" (symbols kept for readable reconcile-loop panics,
      fastetcd's choice). sc-build at 86b327b: build/test/clippy pass;
      release binary 11.1 MiB (was 14.3), 0 .debug_* sections, .symtab kept.
- [x] #30 (2026-11-07) decided by the owner (2026-10-09): option 2,
      standalone — the operator does not replace stormcos's static Cilium
      manifests (stormcos moves to flowsdn). README/deck/CHANGELOG record
      it; stormcos#13 (now moot) is for stormcos to close. #26/#28
      are no longer stormcos prerequisites.
- [x] #19 (2026-10-10) owner approved option 1 (2026-10-09): an opt-in
      disruptive suite. Plan: `test/src/drift.rs`, suite `drift-heal`
      (declared in a new `test/requires.toml` with `budget_secs` and
      `kube_system_writes = ["ConfigMap/cilium-config", "DaemonSet/cilium"]`):
      flip `debug` in cilium-config and wait for it back; orphan-delete
      DaemonSet/cilium and wait for a new one, Ready; restore from the
      snapshot if not healed. Runner side is stormcentral#501 (propose after).
      Closed 2026-11-07: suite built (307f3c3, 1275503); sc-build rc=0 at
      b62362b (root 131+5+3, test/ 33, clippy clean). Live run waits on
      stormcentral#501 and on #16's decision (no test machine runs the
      operator, #30); tracked on #16.
- [ ] #32 VLAN layer. Decided 2026-11-10 (master, as recommended): 1(a) a
      VLAN-only controller (`run --controllers vlan`, Cilium controller never
      starts, Network CRD never registered) on stormcos; 2(a) our own node
      agent (`node-agent`, DaemonSet) touching only `vlan_filtering` and the
      VLAN entries it added on the uplink ports of the one bridge it is given.
      Plan: `src/vlan/` (crd, pure render/validate/status, controller, agent,
      netlink); `deploy/crds/network.storm.io_vlans.yaml`; `deploy/vlan.yaml`;
      then the `vlan` test suite in `test/`. Ships first: address `none`,
      `dhcp`, `static` (pod-supplied `ips`); an operator-assigned pool needs a
      webhook (#24) or a cluster IPAM plugin, split out. Namespace default is
      a namespace annotation the operator writes; the kubelet reading it is
      rustkube-node's (filed there). Live check also needs stormcos#495.
      2026-11-10 CODE DONE at 081aead: sc-build rc=0 (164+5+3 root tests,
      test/ 36, clippy both). No image yet: network-operator is not a
      component (#27, master noted). Live `vlan` suite waits on #27,
      stormcentral#1333 (runner grants), rustkube-node#346 (ns default),
      #347 (isolation); dhcp on stormcos#913. Deck overflow pre-existing: #40.
      2026-11-21: #27 closed (image f22c3c982493) and stormcos#495 closed
      (cni-bin plugins). Still open, untouched since 11-13/19:
      stormcentral#1333 (grants), rustkube-node#346/#347/#351 (podIP, which
      the isolation probe needs), stormcos-options#23 (how deploy/vlan.yaml
      reaches a test machine), stormcos#913 (dhcp only). No code change;
      closes on a passing `vlan` run.
      2026-11-24: same six still open, no activity (checked with gh). Asked
      the owner: keep #32 open for the live run, or close on the code (as
      #16 was) and move the live `vlan` run to #57. Stopped there.
      2026-12-18: code remains complete. Live acceptance still waits on
      stormcentral#1333 (runner VLAN writes), rustkube-node#346/#347/#351
      (namespace default, isolation, podIP), and stormcos-options#23
      (deploying the VLAN option). stormcos#913 remains DHCP-only. Keep #32
      open until the `vlan` suite passes on a test machine.
      2026-12-18: stormcentral#1333 closed with runner grants; request the
      live `vlan` suite. The VLAN option is still not deployed to a test
      machine (stormcos-options#23), and rustkube-node#346/#347/#351 remain
      open. Move #32 behind the next implementation blocker if the run
      cannot exercise the layer; a passing live run still closes it.
- [x] #27 golden (decided #18). Shape, from stormcos's optional-operator
      precedent (stormcos docs/OPTIONS.md; nfsop, stormblock-operator):
      registry kind `service`, `start = false` (carried, never booted; #30),
      binary at /usr/sbin/network-operator; `deploy/stormcos/vlan.yaml`
      (image = golden name `network-operator`, `--controllers vlan` + the
      agent DaemonSet) for a stormoptions catalog entry (stormcos-options).
      Registry entry: the master runs `component add` (session token can't,
      #829). v0.4.0 (the VLAN layer) is the version the first image carries.
      2026-11-10: repo side done (0ae6eb9 deploy/stormcos/vlan.yaml +
      tests/deploy.rs; edcceb4 docs; v0.4.0 tagged d519c7d, sc-build rc=0).
      Waiting on the registry entry (owner's setting; command on #27, noted
      to the master); then `component build network-operator`. Catalog
      entry filed: stormcos-options#23.
      2026-11-20: master added the registry entry (export matches #27's
      command, start=false); image build 31bd4d7acc59 requested at 0068cce.
      Close when the image exists and `component fetch` returns the binary.
      A release carries it only once stormcos's image.toml lists it
      (member + `carried`): filed stormcos#1475. Live use also needs
      stormcos-options#23.
      2026-11-21 CLOSED: image registry/network-operator:f22c3c982493 (v0.4.0
      at 8e18866); `component fetch` returned network-operator, sha256
      d2b7aecd…62a7 checked, `--version` 0.4.0, dry-run renders. stormcos
      82cb0f9 carries it (#1475 done). README/deck/CHANGELOG at d293007;
      sc-build there: build, 191+3+6+3 tests, clippy pass; slide check fails
      8/12 (pre-existing #40; auto-filed dup #52 closed).
- [x] #43 (2026-11-18, P-1 no stubs): `ipsec` removed from the
      `EncryptionType` enum / CRD (was rejected at validation) -> gap #44;
      dual-stack comments in render/config.rs reworded -> gap #45. README,
      deck, CHANGELOG updated.
- [x] #44 (2026-11-18) IPsec back in the API. Plan: `src/ipsec.rs` —
      pure key-line build/parse, SPI rotation (n%15+1, `+` per-tunnel keys,
      rfc4106(gcm(aes)) 20-byte key/128), `plan()` = keep/create/rotate/
      wait; async `ensure` creates `kube-system/cilium-ipsec-keys` if absent
      (owner-ref'd + labelled ours, never overwritten), rotates on the
      Network annotation `network.storm.io/ipsec-key-rotation` changing (not
      twice inside the 5m rotation window), deletes only our Secret when
      encryption leaves ipsec. Render: `enable-ipsec`, `ipsec-key-file`,
      key watcher, rotation duration; agent mounts the Secret at /etc/ipsec.
      Key from /dev/urandom (no new crate: no local cargo to relock). Ipsec
      golden via sc-build `UPDATE_GOLDEN=1`.
      2026-11-18 CODE DONE: 0abde4d (feature), 070b9fd (docs); golden from
      sc-build at 070b9fd (177 unit + 6 golden, clippy clean; differs from
      overlay only in the 5 ipsec keys + the agent mount/volume). Parity:
      stormcos runs no IPsec, so nothing to compare. Not run on a cluster
      (no test machine runs the operator, #30/#16).
- [x] #45 (2026-11-18) IPv6 / dual-stack. Plan: `clusterNetwork` and
      `serviceNetwork` take IPv4 and/or IPv6 CIDRs; the families present
      turn on `enable-ipv4`/`enable-ipv6` (+ masquerade); both lists must
      cover the same families. New `ipam.clusterPoolIPv6MaskSize` (default
      120, the chart's; 1–128, longer than each v6 pool prefix, at most 16
      bits more — Cilium's cidrset limit). cluster-pool and native routing
      split the CIDRs per family (`cluster-pool-ipv{4,6}-cidr`,
      `ipv{4,6}-native-routing-cidr`); BGP peers gain the ipv6 family. Fixes
      today's bug: a v6 CIDR went into the ipv4 keys. clusterNetwork stays
      immutable (no in-place v4 -> dual-stack). Golden `dual-stack` (native);
      CRD + golden via sc-build. Not provable live: no IPv6 test machine.
      2026-11-18 CODE DONE: 09ae765 (feature), 6aadaf5 (docs); CRD and
      `dual-stack` golden generated under sc-build (184 unit tests, clippy
      clean). Golden vs native: only the 3 ipv6 cluster-pool/routing keys and
      enable-ipv6(+masq) true; IPv4-only goldens unchanged. Not seen live.
- [ ] #46 (2026-11-20, P1 review finding 067b10625fd1) every Network CR
      reconciled the same kube-system install. Fix: `controller::reconcile`
      acts only on the `Network` named `cluster`; any other gets
      `health::not_the_cluster_network` (Degraded, reason
      `NotTheClusterNetwork`), written only when changed, and
      `await_change`. No admission check (CEL/webhook not used; #24).
- [x] #47 (2026-11-20, P1 review finding 32389d356451) ConfigMap keys the
      render drops survived rustkube's merge apply. Fix: `apply_one` follows a
      ConfigMap apply with `enforce_exact_data` (GET, pure `exact_data` diff of
      data/binaryData, PUT with the read resourceVersion, 5 tries on 409).
      ee7ea4e; sc-build rc=0 there 2026-11-21 (191 unit + 3+6+3, clippy
      clean). Not run on a cluster (no test machine runs the operator, #30).
- [x] #48 (2026-11-21, P1 review finding 4337dd4c99d7) a ConfigMap-only
      edit never rolled Cilium. Fix: pod-template annotation
      `network.storm.io/config-hash` (render/util.rs `config_hash`, FNV-1a 64
      length-prefixed, pinned value) on the agent DS + cilium-operator (of
      `cilium-config`) and hubble-relay (of its config); health: a status
      with an older `observedGeneration` is `RolloutInProgress`. Goldens
      gain only the annotation (hashes computed independently in Python).
      1a00f9b + 7cc619d (ipsec golden check: operator may differ by the hash
      only, and must). sc-build rc=0 at 7cc619d: 197 unit + 3+6+3, test/ 36,
      clippy both (auto-filed #53 from 1a00f9b closed by it). Not run on a
      cluster (no test machine runs the operator, #30).
- [x] #49 (2026-11-21, P1 review finding 107fe0bf559c, security) a VLAN's
      named `uplink` could be a pod's veth/tap and the agent tagged it. Fix:
      `agent::targets` accepts a named port only if `uplink` (NIC/bond),
      else a problem `uplink X on bridge B is not a NIC or bond` (shows in
      the VLAN's pendingNodes). Test `a_named_uplink_that_is_a_pods_port_is_rejected`.
      ddb4477; README + CHANGELOG. CRD text unchanged (already says NIC/bond).
      sc-build rc=0 at c36d8ee: 198 unit + 3+6+3, clippy clean (at ddb4477).
- [x] #50 (2026-11-21, P1 review, src/vlan/mod.rs) three findings:
      `6719493814e7` delete/overwrite a NAD only if `is_ours` (managed-by +
      name == vlan label); `9eb5fa65fc34` missing allowed namespaces ->
      waiting; `e7e9492310d5` a node with no readable agent report is
      pending (agent DS runs on every node; no opt-out). One test each;
      README/CHANGELOG; CRD text (pendingNodes) regenerated under sc-build.
      dab468a (fix) + 367b883 (CRD); sc-build rc=0 at 367b883: 201 unit +
      3+6+3, test/ 36, clippy both. Not run on a cluster (#30/#16).
- [x] #51 (2026-11-21, P1 review finding 9a9978e141ed) a failed namespace
      default write still gave Ready. Fix: pure `vlan::record_default_write`
      (error, or returned annotation != wanted -> waiting on the wanted VLAN
      and the one still named); controller passes the patch result. Test
      `a_failed_namespace_default_write_keeps_the_vlan_waiting`.
      ad5a57a; sc-build rc=0 there: 202 unit + 3+6+3, test/ 36, clippy
      both. Not run on a cluster (#30/#16).
- [x] #55 (2026-11-23, P1 secret scan at 710d328) `generic-api-key` at
      `src/render/lb.rs:314`: false positive (a Cilium kind name compared to
      `r.api.kind`). Fix: `by_kind` test helper for all 8 lookups in lb.rs
      tests, no allowlist. cb4952d; sc-build there: build, 202 unit +
      3+6+3, clippy clean. (An extra whole-crate `cargo fmt --check` failed
      on pre-existing drift, none in lb.rs; auto-filed #56 closed.)
- [x] #59 and #60 (2026-12-18) removed an unverified requeue interval from
      the deck and an unsupported conclusion from the research note.
- [ ] #61 (2026-12-18) BIG TCP code: `NodeDevice` per-node CRD, physical NIC
      validation, driver `tso_max_size` gate, one rtnetlink write for both
      GSO/GRO pairs, readback and per-device status. Unit and CRD tests passed
      in sc-build cabe8bf0f1 at 0de6663. Live before/after on the blades'
      mlx5 pair (iperf3 and stormblock bench) remains on the issue.
- [x] #62 (2026-12-18) Hubble and agent metrics Services follow the
      `serviceNetwork` families in order: `SingleStack` for one family,
      `RequireDualStack` for two. Unit and golden coverage includes IPv4,
      IPv6, dual-stack and reversed order. Live IPv6 verification belongs
      to #57 when an IPv6-capable operator cluster exists.
- [x] #63 (2026-12-18) formatted existing Rust in the root and `test/`
      crates; `make fmt-check` checks both without targeting one source file.
- [x] #16 test containers — CODE DONE (`test/`, see test/README.md), awaiting
      the first on-cluster run. Verified so far: 25 suite unit tests +
      clippy under sc-build; image built and smoke-run with podman on dev;
      stormcentral's runner built it (test/build.sh + podman build) and pushed
      it to C2NR0Q2's registry (run a845a17d5c, 2a1232c). stormcentral#56
      (`@@RESULT` parse) has a fix in stormcentral (20a570b, 15:07 2026-09-27),
      not yet exercised: the next run (dcae784bb9, 9998abd) stopped earlier,
      at the image lookup, because C2NR0Q2's sbregistry (:5100) refused
      connections (apiserver /readyz 200; still refused 10 min
      later, every component's runs hit it). stormcos#135 /
      stormcentral#71 cleared 2026-09-28 (C2NR0Q2 on 11.51, :5100 answers);
      stormcentral's own run fe3fc66b32 then failed the image push (broken
      pipe mid-blob), fixed in stormblock-registry v0.24.1 (#56 there). Next: `stormcentral test run
      network-operator short` on C2NR0Q2, fix what it finds, then medium.
      2026-11-07: short queued at 10723b4 on C2NR0Q2 (1bc645da06), pvetest2
      (3eb33d06aa), server8 (72c105db74); C2NR0Q2 skipped (#791, pve first).
      Owner decision posted (needs-owner): since #30 no test machine may run
      the operator, so suites can only skip — close on plumbing (rec.), a
      non-stormcos rustkube target, or a one-off cluster.
      First live result (3eb33d06aa, pvetest2): all 5 failed with "no pod
      \"test\"": rustkube-node sets HOSTNAME to the container name
      (rustkube-node#320, evidence added). Fixed in b6bab5d (find own pod by
      podIP; workloads get POD_NAME). sc-build passed at b62362b; short re-queued there.
      Expect exit 2 on the Network/nodes checks until stormcentral#55
      (cluster-scoped read for test runs).
      2026-11-10: master's decision (for the owner): prove the container
      and runner on stormcos (skips expected); the operator's own proof
      waits for a non-stormcos rustkube cluster; P3. Re-runs at 831dbc1
      still failed (pod lookup: the Job pod has no podIP on 12.74.7-flowsdn,
      rustkube-node#351); fixed in 3c4c2ff (sole candidate). Short at
      3c4c2ff PASSED on pvetest1 (cc9b077f0d) and pvetest2 (b12b5e1664):
      5 skips, exit 0: the plumbing is proven. Item moved after #27 (an
      image is needed before the operator can run anywhere).
      2026-11-21: #27 closed (image f22c3c982493), so the only blocker is a
      non-stormcos rustkube cluster. Needs-owner, re-posted on #16: close on
      plumbing + split the operator checks (rec.), a non-stormcos target, or
      a one-off cluster. Stopped there; no code change.
      2026-11-24 CLOSED (master's decision, option 1; not an owner call, so
      `needs-owner` removed): closed on the verified plumbing. The live
      short/medium/long run and the operator-level checks (#9, #12-#15,
      #19, #44, #45, #47, #48) moved to #57 (P3), which waits for a
      non-stormcos rustkube cluster (+ stormcentral#55/#501,
      rustkube-node#351).
- Open: #8 (drift-heal test + must-gather; collector filed as
  stormcos_qa#22; 2026-10-06 nothing left here — proposed after
  decision #19, which picks where drift-heal runs) — P3. #9 also carries the envoy tag mismatch
  (1.36.9 here, a tag; stormcos-cilium runs Envoy in the agent, so pins
  none — #20).
  stormcos never runs this operator's Cilium half (#21, #30 standalone;
  stormcos moves to flowsdn). Since 82cb0f9 (stormcos#1475) it carries the
  golden, `start = false`, for the VLAN option only. Its
  `editions/kubernetes.toml` is the pre-pivot plan, not the image; the image
  runs Cilium from static manifests with the same kube-system object names
  we render, so the two must never run on one cluster.
- Docs pass 2026-11-07 (since 2026-10-16): the only code change was the `test/` pod-discovery fix (b6bab5d); `src/` is unchanged, so README/deck were already right bar #30, which is recorded. Open doc-vs-code gaps are issues: #31 (stormlb VIP API), #28/#29 (parity), #34 (rustls/tokio bump).
- Where the last session stopped (2026-09-27): issue validation pass done
  (all open issues still real, priorities confirmed); comment mining filed
  stormcos_qa#22 and added the envoy pin to #9; docs re-verified against the
  code (second pass: test/README env table). Second validation pass
  2026-09-28: unchanged; #16 status posted. (Superseded: #16 closed
  2026-11-24; the live run is #57, waiting on a non-stormcos cluster.)
- Owner decisions pending: #18 (a golden, or stay a preloaded container) P2;
  #19 (where drift-heal is tested — test Jobs may not touch kube-system) P3;
  2026-10-06 narrowed to option 1 (opt-in disruptive kube-system test in the
  standard) vs 3 (unit tests only) — qa-runner ruled out by stormcos_qa#14's
  answer (qa tests run in a test container too); now `needs-owner`.
  #20 (is standalone cilium-envoy supported on stormcos; where its tag is
  pinned — pairs with stormcos#153) P3. #24 (validating webhook: cert
  source, url vs service, failurePolicy) P3, `needs-owner`. #23 (k8sServiceHost: kubelet-
  injected, resolved at reconcile, or required) P2, `needs-owner`. On
  GitHub (2026-10-06) #18 has no decision label and #19/#20 carry
  `owner-later`, so #23 and #24 are in the owner's Decisions queue.

## Status

v0.5.1. Renders, applies, drift-heals and reports on Cilium for all five
modes plus the optional standalone Envoy; serves `/healthz`, `/readyz`,
`/metrics` on :9446; and carries the VLAN layer (`VLAN` CR, `run
--controllers vlan`, `node-agent`, #32). Standalone (#30): it does not
replace stormcos's static Cilium manifests. Ships as a stormcentral golden
carried with `start = false` (#27; first image f22c3c982493, carried by
stormcos since 82cb0f9 for the VLAN option); the OCI
archive on GitHub releases stops at v0.2.4. Docs refreshed from the code
2026-11-14. The `test/` container's plumbing passes on pvetest1/2 (5 skips,
#16, closed); no operator run on a cluster yet (#57). Open doc-vs-code gaps are issues:
#41 (VLAN address pool), #40 (deck overflow), #31, #28, #29, #34.
