//! Golden-file tests for the render.
//!
//! The render is the operator's whole contract with the cluster, so every mode's
//! full manifest set is checked in under `tests/golden/`. A diff here is a
//! deliberate change to what gets installed and should be reviewed as such.
//!
//! Regenerate after an intended change:
//!
//! ```text
//! UPDATE_GOLDEN=1 cargo test --test golden
//! ```

use std::path::PathBuf;

use network_operator::crd::{ImagesSpec, Mode, Network};
use network_operator::modes::{resolve, resolve_network};
use network_operator::render;

const MODES: [(&str, Mode); 5] = [
    ("overlay", Mode::Overlay),
    ("native", Mode::Native),
    ("bgp", Mode::Bgp),
    ("encrypted", Mode::Encrypted),
    ("bare-metal", Mode::BareMetal),
];

/// A `Network` covering every knob a mode might set, so the goldens exercise the
/// LB/BGP paths even for the modes that do not turn them on by default.
fn manifest(mode: &str) -> String {
    let load_balancer = match mode {
        "bgp" => {
            r#"
    loadBalancer:
      pools: ["192.168.8.240/28"]
      bgp:
        localASN: 64512
        peers:
        - address: "192.168.8.1"
          asn: 64512
        - address: "192.168.8.2"
          asn: 64512"#
        }
        "bare-metal" => {
            r#"
    loadBalancer:
      pools: ["192.168.8.240/28"]"#
        }
        _ => "",
    };
    let envoy = match mode {
        "overlay-envoy" => "\n    envoy:\n      enabled: true",
        // IPsec (#44): overlay plus the keyfile config and mount.
        "ipsec" => "\n    encryption:\n      type: ipsec",
        _ => "",
    };
    // Dual-stack (#45): native routing, so both native-routing CIDRs render.
    let (cluster, service) = if mode == "dual-stack" {
        (
            r#"["10.244.0.0/16", "fd00:10:244::/104"]"#,
            r#"["10.96.0.0/12", "fd00:10:96::/112"]"#,
        )
    } else {
        (r#"["10.244.0.0/16"]"#, r#"["10.96.0.0/12"]"#)
    };
    let mode = match mode {
        "overlay-envoy" | "ipsec" => "overlay",
        "dual-stack" => "native",
        m => m,
    };

    format!(
        r#"apiVersion: network.storm.io/v1
kind: Network
metadata:
  name: cluster
spec:
  cni: cilium
  mode: {mode}
  clusterNetwork: {cluster}
  serviceNetwork: {service}
  cilium:
    version: "1.20.2"
    kubeProxyReplacement: true
    k8sServiceHost: "192.168.8.98"
    k8sServicePort: 6443{load_balancer}{envoy}
"#
    )
}

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/golden/{name}.yaml"))
}

fn render_to_yaml(net: &Network) -> String {
    let cfg = resolve_network(net).expect("fixture must resolve");
    let mut out = String::new();
    for object in render::render(&cfg) {
        out.push_str("---\n");
        out.push_str(&serde_yaml::to_string(&object.obj).unwrap());
    }
    out
}

#[test]
fn every_mode_matches_its_golden_manifest() {
    let update = std::env::var_os("UPDATE_GOLDEN").is_some();
    let mut stale = Vec::new();

    for name in MODES
        .iter()
        .map(|(n, _)| *n)
        .chain(["overlay-envoy", "ipsec", "dual-stack"])
    {
        let net: Network = serde_yaml::from_str(&manifest(name)).unwrap();
        let rendered = render_to_yaml(&net);
        let path = golden_path(name);

        if update {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &rendered).unwrap();
            continue;
        }

        let expected = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{}: {e} — run UPDATE_GOLDEN=1 cargo test", path.display()));
        if expected != rendered {
            stale.push(name);
        }
    }

    assert!(
        stale.is_empty(),
        "render changed for {stale:?} — review the diff, then re-run with UPDATE_GOLDEN=1"
    );
}

/// The manifests shipped in `examples/` are the documented entry point, so a
/// field rename that breaks them has to fail the build.
#[test]
fn shipped_examples_parse_and_resolve() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut checked = 0;

    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        // The VLAN example (#32) is a VLAN plus a pod using it: each VLAN
        // document must parse and validate; the rest is illustration.
        if text.contains("kind: VLAN") {
            use serde::Deserialize;
            let mut vlans = 0;
            for doc in serde_yaml::Deserializer::from_str(&text) {
                let v = serde_yaml::Value::deserialize(doc).unwrap();
                if v["kind"].as_str() != Some("VLAN") {
                    continue;
                }
                let vlan: network_operator::vlan::crd::Vlan = serde_yaml::from_value(v)
                    .unwrap_or_else(|e| panic!("{} does not parse as a VLAN: {e}", path.display()));
                network_operator::vlan::validate(&vlan.spec)
                    .unwrap_or_else(|e| panic!("{} is not a valid VLAN: {e}", path.display()));
                vlans += 1;
            }
            assert!(vlans > 0);
            checked += 1;
            continue;
        }
        let net: Network = serde_yaml::from_str(&text)
            .unwrap_or_else(|e| panic!("{} does not parse as a Network: {e}", path.display()));
        resolve_network(&net)
            .unwrap_or_else(|e| panic!("{} does not resolve: {e}", path.display()));
        checked += 1;
    }

    assert!(checked >= 2, "expected the example manifests to be present");
}

/// Field names that appear in README.md and the examples. Serde's camelCase
/// mangles acronyms, so these are pinned by hand and worth guarding.
#[test]
fn acronym_field_names_survive_a_round_trip() {
    let yaml = r#"apiVersion: network.storm.io/v1
kind: Network
metadata:
  name: cluster
spec:
  mode: bgp
  clusterNetwork: ["10.244.0.0/16"]
  serviceNetwork: ["10.96.0.0/12"]
  cilium:
    k8sServiceHost: "192.168.8.98"
    ipam:
      clusterPoolIPv4MaskSize: 25
      clusterPoolIPv6MaskSize: 112
    loadBalancer:
      pools: ["192.168.8.240/28"]
      bgp:
        localASN: 64512
        peers:
        - address: "192.168.8.1"
          asn: 64512
"#;
    let net: Network = serde_yaml::from_str(yaml).unwrap();
    let cfg = resolve_network(&net).unwrap();
    assert_eq!(cfg.cluster_pool_ipv4_mask_size, 25);
    assert_eq!(cfg.cluster_pool_ipv6_mask_size, 112);
    assert_eq!(cfg.bgp_local_asn, 64512);

    // And back out again under the same names.
    let round_tripped = serde_yaml::to_string(&net.spec).unwrap();
    assert!(round_tripped.contains("clusterPoolIPv4MaskSize"));
    assert!(round_tripped.contains("clusterPoolIPv6MaskSize"));
    assert!(round_tripped.contains("localASN"));
}

/// An upgrade must change image references and nothing else — the property
/// that makes `spec.cilium.version` (or `images`) a safe knob to turn.
#[test]
fn an_image_change_only_moves_image_references() {
    const D: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
    let base: Network = serde_yaml::from_str(&manifest("overlay")).unwrap();
    let cfg = resolve_network(&base).unwrap();
    let mut bumped = base.clone();
    bumped.spec.cilium.as_mut().unwrap().images = Some(ImagesSpec {
        agent: Some(format!("quay.io/cilium/cilium@{D}")),
        operator: Some(format!("quay.io/cilium/operator-generic@{D}")),
        hubble_relay: Some(format!("quay.io/cilium/hubble-relay@{D}")),
    });

    let before = render_to_yaml(&base);
    let after = render_to_yaml(&bumped);
    assert_ne!(before, after);
    let moved = before
        .replace(&cfg.agent_image, &format!("quay.io/cilium/cilium@{D}"))
        .replace(
            &cfg.operator_image,
            &format!("quay.io/cilium/operator-generic@{D}"),
        )
        .replace(
            &cfg.hubble_relay_image,
            &format!("quay.io/cilium/hubble-relay@{D}"),
        );
    assert_eq!(moved, after);
}

/// Two clusters that differ only in a runtime-changeable field must not differ
/// in anything structural (selectors, names, kinds).
#[test]
fn runtime_changeable_fields_do_not_move_object_identities() {
    for (name, mode) in MODES {
        let net: Network = serde_yaml::from_str(&manifest(name)).unwrap();
        let cfg = resolve_network(&net).unwrap();
        let ids: Vec<String> = render::render(&cfg).iter().map(|r| r.id()).collect();

        let mut spec = net.spec.clone();
        spec.cilium.as_mut().unwrap().mtu = Some(9000);
        let mutated = resolve(&spec).unwrap();
        let mutated_ids: Vec<String> = render::render(&mutated).iter().map(|r| r.id()).collect();

        assert_eq!(
            ids, mutated_ids,
            "mode {name} ({mode:?}) changed object identities on an mtu change"
        );
    }
}

/// IPsec (#44) is overlay plus the keyfile: the same objects, and only
/// cilium-config and the agent DaemonSet differ — bar the config-hash
/// annotation on cilium-operator's template, which follows cilium-config
/// (#48). The keyfile Secret itself is not rendered (its key is random) —
/// src/ipsec.rs creates it.
#[test]
fn ipsec_only_touches_the_config_and_the_agent() {
    let render_of = |name: &str| {
        let net: Network = serde_yaml::from_str(&manifest(name)).unwrap();
        render::render(&resolve_network(&net).unwrap())
    };
    let (plain, ipsec) = (render_of("overlay"), render_of("ipsec"));
    let ids = |objs: &[render::Rendered]| objs.iter().map(|r| r.id()).collect::<Vec<_>>();
    assert_eq!(ids(&plain), ids(&ipsec));

    // Each object without its template's config hash (#48), which moves with
    // cilium-config by design.
    let unhashed = |r: &render::Rendered| {
        let mut v = serde_json::to_value(&r.obj).unwrap();
        if let Some(a) = v
            .pointer_mut("/spec/template/metadata/annotations")
            .and_then(|a| a.as_object_mut())
        {
            a.remove("network.storm.io/config-hash");
        }
        v
    };
    let mut changed = Vec::new();
    let mut rehashed = Vec::new();
    for (a, b) in plain.iter().zip(&ipsec) {
        if unhashed(a) != unhashed(b) {
            changed.push(a.id());
        } else if serde_json::to_value(&a.obj).unwrap() != serde_json::to_value(&b.obj).unwrap() {
            rehashed.push(a.id());
        }
    }
    assert_eq!(
        changed,
        [
            "ConfigMap/kube-system/cilium-config",
            "DaemonSet/kube-system/cilium"
        ]
    );
    // The operator reads cilium-config too, so ipsec must roll it.
    assert_eq!(rehashed, ["Deployment/kube-system/cilium-operator"]);
    assert!(!ids(&ipsec).iter().any(|id| id.starts_with("Secret/")));
}
