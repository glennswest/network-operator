//! Mode resolution: `NetworkSpec` (sparse, mode-driven) -> [`EffectiveConfig`]
//! (dense, every knob concrete).
//!
//! This is the whole of the operator's policy and it is deliberately pure — no
//! client, no I/O — so the mode table is unit-testable and the render layer
//! below it never has to ask "what did the mode mean?".
//!
//! The rule from README.md: **`mode` sets defaults; any explicitly set
//! `spec.cilium.*` field overrides its mode default.** Modes are presets, not a
//! straitjacket.

use std::fmt;

use ipnet::IpNet;

use crate::crd::{
    Announce, EncryptionType, HostRouting, IpamMode, Mode, Network, NetworkSpec, RoutingMode,
};

/// Cilium version installed when the CR does not name one. Must have a row in
/// [`crate::pins::PINS`]; a test holds it to that.
pub const DEFAULT_CILIUM_VERSION: &str = "1.20.2";
/// Image registry prefix used when the CR does not override it.
pub const DEFAULT_REGISTRY: &str = "quay.io/cilium";
/// `cilium-envoy` tag for the standalone Envoy DaemonSet (off by default).
///
/// Envoy is versioned independently of Cilium and the tag encodes an Envoy
/// version, a build number and a commit sha — none of it derivable from
/// `spec.cilium.version`. Taken from a known-good 1.19.6 install. It is the one
/// image still named by tag: stormcos-cilium runs Envoy inside the agent and
/// pins no `cilium-envoy`, so there is no digest to follow — where it should be
/// pinned is #20. Override per-cluster with `spec.cilium.envoy.image`.
pub const DEFAULT_ENVOY_TAG: &str = "v1.36.9-1782267392-edeb3f2af56c37c407efa1f63f0b32f595399bbc";
/// Namespace every rendered object lands in.
pub const NAMESPACE: &str = "kube-system";

/// A fully resolved cluster network. Every field the render layer needs, with
/// no `Option` left to interpret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectiveConfig {
    /// Name of the owning `Network` object (for owner references and labels).
    pub network_name: String,
    /// `metadata.uid` of the owning `Network`, when reconciling a live object.
    pub network_uid: Option<String>,

    pub mode: Mode,
    pub cluster_network: Vec<String>,
    pub service_network: Vec<String>,

    pub version: String,
    pub registry: String,
    /// Image references, pinned by digest (see [`crate::pins`]).
    pub agent_image: String,
    pub operator_image: String,
    /// Empty when Hubble is off and nothing pins it.
    pub hubble_relay_image: String,

    pub ipam: IpamMode,
    pub cluster_pool_ipv4_mask_size: u8,
    pub cluster_pool_ipv6_mask_size: u8,
    pub routing: RoutingMode,
    /// Native routing only: program per-node routes for directly-reachable nodes.
    pub auto_direct_node_routes: bool,
    /// 0 means auto-detect.
    pub mtu: i32,
    pub kube_proxy_replacement: bool,
    pub host_routing: HostRouting,
    pub encryption: EncryptionType,

    pub k8s_service_host: String,
    pub k8s_service_port: u16,

    pub lb_ipam: bool,
    pub lb_pools: Vec<String>,
    pub announce: Announce,
    pub bgp_local_asn: i64,
    pub bgp_peers: Vec<(String, i64)>,

    /// Hubble flow server in the agent, plus `hubble-relay`.
    pub hubble: bool,

    pub envoy: bool,
    pub envoy_image: String,

    pub cluster_name: String,
    pub cluster_id: u32,
}

impl EffectiveConfig {
    /// Whether any BGP object should be rendered.
    pub fn bgp_enabled(&self) -> bool {
        self.announce == Announce::Bgp
    }

    /// The pod CIDRs of one family, in spec order (#45).
    pub fn pod_cidrs(&self, v6: bool) -> Vec<String> {
        family(&self.cluster_network, v6)
    }

    /// IPv4 is on when any pod CIDR is IPv4.
    pub fn ipv4(&self) -> bool {
        !self.pod_cidrs(false).is_empty()
    }

    /// IPv6 is on when any pod CIDR is IPv6; both together are dual-stack.
    pub fn ipv6(&self) -> bool {
        !self.pod_cidrs(true).is_empty()
    }

    /// The LoadBalancer pool CIDRs of one family.
    pub fn lb_pool_cidrs(&self, v6: bool) -> Vec<String> {
        family(&self.lb_pools, v6)
    }
}

/// The entries of a (validated) CIDR list in one family. IPv6 is told by its
/// `:`, so this stays a pure string filter.
fn family(cidrs: &[String], v6: bool) -> Vec<String> {
    cidrs
        .iter()
        .filter(|c| c.contains(':') == v6)
        .cloned()
        .collect()
}

/// Why a `Network` spec could not be resolved into a config we would install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidationError {
    pub field: String,
    pub message: String,
}

impl ValidationError {
    fn new(field: &str, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.field, self.message)
    }
}

impl std::error::Error for ValidationError {}

/// Resolve a live `Network` object, carrying its name/uid through for owner refs.
pub fn resolve_network(net: &Network) -> Result<EffectiveConfig, ValidationError> {
    let mut cfg = resolve(&net.spec)?;
    cfg.network_name = net
        .metadata
        .name
        .clone()
        .unwrap_or_else(|| crate::crd::NETWORK_NAME.to_string());
    cfg.network_uid = net.metadata.uid.clone();
    Ok(cfg)
}

/// Resolve a bare spec. Applies the mode defaults, then every explicit override,
/// then validates the result as a whole.
pub fn resolve(spec: &NetworkSpec) -> Result<EffectiveConfig, ValidationError> {
    let d = defaults_for(spec.mode);
    let c = spec.cilium.as_ref();

    let ipam = c
        .and_then(|c| c.ipam.as_ref())
        .and_then(|i| i.mode)
        .unwrap_or(d.ipam);
    let routing = c
        .and_then(|c| c.routing.as_ref())
        .and_then(|r| r.mode)
        .unwrap_or(d.routing);
    let announce = c
        .and_then(|c| c.load_balancer.as_ref())
        .and_then(|lb| lb.announce)
        .unwrap_or(d.announce);

    let bgp = c
        .and_then(|c| c.load_balancer.as_ref())
        .and_then(|lb| lb.bgp.as_ref());

    let version = c
        .and_then(|c| c.version.clone())
        .unwrap_or_else(|| DEFAULT_CILIUM_VERSION.to_string());
    let registry = c
        .and_then(|c| c.registry.clone())
        .unwrap_or_else(|| DEFAULT_REGISTRY.to_string());
    let hubble = c
        .and_then(|c| c.hubble.as_ref())
        .and_then(|h| h.enabled)
        .unwrap_or(true);
    let images = resolve_images(
        c.and_then(|c| c.images.as_ref()),
        &version,
        &registry,
        hubble,
    )?;

    let cfg = EffectiveConfig {
        network_name: crate::crd::NETWORK_NAME.to_string(),
        network_uid: None,

        mode: spec.mode,
        cluster_network: spec.cluster_network.clone(),
        service_network: spec.service_network.clone(),

        version,
        registry: registry.clone(),
        agent_image: images.agent,
        operator_image: images.operator,
        hubble_relay_image: images.hubble_relay,

        ipam,
        cluster_pool_ipv4_mask_size: c
            .and_then(|c| c.ipam.as_ref())
            .and_then(|i| i.cluster_pool_ipv4_mask_size)
            .unwrap_or(d.cluster_pool_ipv4_mask_size),
        cluster_pool_ipv6_mask_size: c
            .and_then(|c| c.ipam.as_ref())
            .and_then(|i| i.cluster_pool_ipv6_mask_size)
            .unwrap_or(d.cluster_pool_ipv6_mask_size),
        routing,
        // Direct node routes only mean anything without an overlay, and only
        // help when the nodes actually share a segment — which is what every
        // native-routing mode in the table assumes.
        auto_direct_node_routes: routing == RoutingMode::Native,
        mtu: c.and_then(|c| c.mtu).unwrap_or(d.mtu),
        kube_proxy_replacement: c
            .and_then(|c| c.kube_proxy_replacement)
            .unwrap_or(d.kube_proxy_replacement),
        host_routing: c.and_then(|c| c.host_routing).unwrap_or(d.host_routing),
        encryption: c
            .and_then(|c| c.encryption.as_ref())
            .and_then(|e| e.kind)
            .unwrap_or(d.encryption),

        k8s_service_host: c
            .and_then(|c| c.k8s_service_host.clone())
            .unwrap_or_default(),
        k8s_service_port: c.and_then(|c| c.k8s_service_port).unwrap_or(6443),

        lb_ipam: c
            .and_then(|c| c.load_balancer.as_ref())
            .and_then(|lb| lb.ipam)
            .unwrap_or(d.lb_ipam),
        lb_pools: c
            .and_then(|c| c.load_balancer.as_ref())
            .and_then(|lb| lb.pools.clone())
            .unwrap_or_default(),
        announce,
        bgp_local_asn: bgp.and_then(|b| b.local_asn).unwrap_or(0),
        bgp_peers: bgp
            .map(|b| b.peers.iter().map(|p| (p.address.clone(), p.asn)).collect())
            .unwrap_or_default(),

        hubble,

        envoy: c
            .and_then(|c| c.envoy.as_ref())
            .and_then(|e| e.enabled)
            .unwrap_or(false),
        envoy_image: c
            .and_then(|c| c.envoy.as_ref())
            .and_then(|e| e.image.clone())
            .unwrap_or_else(|| format!("{registry}/cilium-envoy:{DEFAULT_ENVOY_TAG}")),

        cluster_name: c
            .and_then(|c| c.cluster_name.clone())
            .unwrap_or_else(|| "default".to_string()),
        cluster_id: c.and_then(|c| c.cluster_id).unwrap_or(0),
    };

    validate(&cfg)?;
    Ok(cfg)
}

struct Images {
    agent: String,
    operator: String,
    hubble_relay: String,
}

/// Each image from its explicit override if the CR gives one (which must be a
/// digest), else from the pin for `version`. A version with no pin is an error
/// only for an image that is actually needed and not overridden — so a CR can
/// run an unpinned release by naming every image itself.
fn resolve_images(
    overrides: Option<&crate::crd::ImagesSpec>,
    version: &str,
    registry: &str,
    hubble: bool,
) -> Result<Images, ValidationError> {
    let pin = crate::pins::lookup(version);
    let one = |field: &str,
               explicit: Option<&String>,
               repo: &str,
               pinned: Option<&'static str>,
               needed: bool|
     -> Result<String, ValidationError> {
        if let Some(image) = explicit {
            if !crate::pins::is_digest_ref(image) {
                return Err(ValidationError::new(
                    &format!("spec.cilium.images.{field}"),
                    format!("must be pinned by digest (<repository>@sha256:<hex>), got {image:?}"),
                ));
            }
            return Ok(image.clone());
        }
        match pinned {
            Some(digest) => Ok(format!("{registry}/{repo}@{digest}")),
            None if !needed => Ok(String::new()),
            None => Err(ValidationError::new(
                "spec.cilium.version",
                format!(
                    "no digest pin for Cilium {version:?} (pinned: {}); use a pinned version or name \
                     spec.cilium.images.{field} by digest",
                    crate::pins::known_versions()
                ),
            )),
        }
    };
    Ok(Images {
        agent: one(
            "agent",
            overrides.and_then(|o| o.agent.as_ref()),
            "cilium",
            pin.map(|p| p.agent),
            true,
        )?,
        // The generic operator — no cloud IPAM, which is what cluster-pool and
        // kubernetes IPAM both use.
        operator: one(
            "operator",
            overrides.and_then(|o| o.operator.as_ref()),
            "operator-generic",
            pin.map(|p| p.operator),
            true,
        )?,
        hubble_relay: one(
            "hubbleRelay",
            overrides.and_then(|o| o.hubble_relay.as_ref()),
            "hubble-relay",
            pin.map(|p| p.hubble_relay),
            hubble,
        )?,
    })
}

/// The mode table from README.md, as data.
struct ModeDefaults {
    ipam: IpamMode,
    cluster_pool_ipv4_mask_size: u8,
    cluster_pool_ipv6_mask_size: u8,
    routing: RoutingMode,
    mtu: i32,
    kube_proxy_replacement: bool,
    host_routing: HostRouting,
    encryption: EncryptionType,
    lb_ipam: bool,
    announce: Announce,
}

impl ModeDefaults {
    /// The shared baseline every mode starts from; each mode then changes only
    /// the cells where its row differs.
    fn base() -> Self {
        Self {
            ipam: IpamMode::ClusterPool,
            cluster_pool_ipv4_mask_size: 24,
            // The Cilium chart's default: 256 addresses per node.
            cluster_pool_ipv6_mask_size: 120,
            routing: RoutingMode::Tunnel,
            mtu: 0,
            kube_proxy_replacement: true,
            host_routing: HostRouting::Bpf,
            encryption: EncryptionType::None,
            lb_ipam: false,
            announce: Announce::None,
        }
    }
}

fn defaults_for(mode: Mode) -> ModeDefaults {
    let mut d = ModeDefaults::base();
    match mode {
        Mode::Overlay => {}
        Mode::Native => {
            d.routing = RoutingMode::Native;
        }
        Mode::Bgp => {
            d.routing = RoutingMode::Native;
            d.lb_ipam = true;
            d.announce = Announce::Bgp;
        }
        Mode::Encrypted => {
            d.encryption = EncryptionType::Wireguard;
        }
        Mode::BareMetal => {
            d.lb_ipam = true;
            d.announce = Announce::L2;
        }
    }
    d
}

fn validate(cfg: &EffectiveConfig) -> Result<(), ValidationError> {
    if cfg.cluster_network.is_empty() {
        return Err(ValidationError::new(
            "spec.clusterNetwork",
            "at least one pod CIDR is required",
        ));
    }
    let pods = families("spec.clusterNetwork", &cfg.cluster_network)?;
    if cfg.service_network.is_empty() {
        return Err(ValidationError::new(
            "spec.serviceNetwork",
            "at least one service CIDR is required",
        ));
    }
    let services = families("spec.serviceNetwork", &cfg.service_network)?;
    // A family with pods but no Services (or the reverse) is half a stack:
    // Services of that family get no ClusterIP, or pods cannot reach them.
    if pods != services {
        return Err(ValidationError::new(
            "spec.serviceNetwork",
            format!(
                "must cover the same IP families as clusterNetwork (pods: {}, services: {})",
                family_names(pods),
                family_names(services)
            ),
        ));
    }

    // cluster-pool carves per-node /N blocks out of each pod CIDR; a mask that
    // is not strictly longer than the pool leaves room for exactly zero nodes.
    if cfg.ipam == IpamMode::ClusterPool {
        if pods.0 {
            check_node_mask(
                &cfg.cluster_network,
                false,
                cfg.cluster_pool_ipv4_mask_size,
                "spec.cilium.ipam.clusterPoolIPv4MaskSize",
                32,
            )?;
        }
        if pods.1 {
            check_node_mask(
                &cfg.cluster_network,
                true,
                cfg.cluster_pool_ipv6_mask_size,
                "spec.cilium.ipam.clusterPoolIPv6MaskSize",
                128,
            )?;
        }
    }

    if cfg.k8s_service_host.is_empty() {
        return Err(ValidationError::new(
            "spec.cilium.k8sServiceHost",
            "required — the agent must reach the apiserver before Services exist",
        ));
    }
    if cfg.k8s_service_port == 0 {
        return Err(ValidationError::new(
            "spec.cilium.k8sServicePort",
            "must be non-zero",
        ));
    }

    if cfg.version.trim().is_empty() {
        return Err(ValidationError::new(
            "spec.cilium.version",
            "must not be empty",
        ));
    }

    if cfg.mtu != 0 && !(576..=9216).contains(&cfg.mtu) {
        return Err(ValidationError::new(
            "spec.cilium.mtu",
            "must be 0 (auto) or between 576 and 9216",
        ));
    }

    if cfg.lb_ipam {
        if cfg.lb_pools.is_empty() {
            return Err(ValidationError::new(
                "spec.cilium.loadBalancer.pools",
                "at least one pool CIDR is required when LB-IPAM is enabled",
            ));
        }
        for cidr in &cfg.lb_pools {
            parse_cidr("spec.cilium.loadBalancer.pools", cidr)?;
        }
    }
    if cfg.announce != Announce::None && !cfg.lb_ipam {
        return Err(ValidationError::new(
            "spec.cilium.loadBalancer.announce",
            "announcing requires loadBalancer.ipam to be enabled",
        ));
    }

    if cfg.bgp_enabled() {
        // Cilium's BGP control plane needs native routing to advertise pod CIDRs
        // that the fabric can actually route to; behind an overlay the advertised
        // prefixes are unreachable.
        if cfg.routing != RoutingMode::Native {
            return Err(ValidationError::new(
                "spec.cilium.routing.mode",
                "BGP announcements require native routing",
            ));
        }
        if !(1..=4_294_967_295).contains(&cfg.bgp_local_asn) {
            return Err(ValidationError::new(
                "spec.cilium.loadBalancer.bgp.localASN",
                "must be a valid ASN (1-4294967295)",
            ));
        }
        if cfg.bgp_peers.is_empty() {
            return Err(ValidationError::new(
                "spec.cilium.loadBalancer.bgp.peers",
                "at least one peer is required for BGP announcements",
            ));
        }
        for (addr, asn) in &cfg.bgp_peers {
            if addr.parse::<std::net::IpAddr>().is_err() {
                return Err(ValidationError::new(
                    "spec.cilium.loadBalancer.bgp.peers",
                    format!("peer address {addr:?} is not an IP address"),
                ));
            }
            if !(1..=4_294_967_295).contains(asn) {
                return Err(ValidationError::new(
                    "spec.cilium.loadBalancer.bgp.peers",
                    format!("peer {addr} has an invalid ASN {asn}"),
                ));
            }
        }
    }

    // Cluster identity: ClusterMesh requires a distinct id per cluster, and
    // Cilium caps it at 255.
    if cfg.cluster_name.trim().is_empty() {
        return Err(ValidationError::new(
            "spec.cilium.clusterName",
            "must not be empty",
        ));
    }
    if cfg.cluster_id > 255 {
        return Err(ValidationError::new(
            "spec.cilium.clusterID",
            "must be between 0 and 255",
        ));
    }

    Ok(())
}

/// Which IP families a CIDR list covers: (IPv4, IPv6). Every entry must parse.
fn families(field: &str, cidrs: &[String]) -> Result<(bool, bool), ValidationError> {
    let mut out = (false, false);
    for cidr in cidrs {
        match parse_cidr(field, cidr)? {
            IpNet::V4(_) => out.0 = true,
            IpNet::V6(_) => out.1 = true,
        }
    }
    Ok(out)
}

fn family_names((v4, v6): (bool, bool)) -> &'static str {
    match (v4, v6) {
        (true, true) => "IPv4+IPv6",
        (true, false) => "IPv4",
        (false, true) => "IPv6",
        (false, false) => "none",
    }
}

/// The per-node mask for one family against that family's pod CIDRs. IPv6 also
/// has a ceiling: Cilium's cluster-pool allocator (Kubernetes' cidrset) refuses
/// a mask more than 16 bits longer than the pool, so the chart's /120 default
/// needs a pool of /104 or longer.
fn check_node_mask(
    cluster_network: &[String],
    v6: bool,
    mask: u8,
    field: &str,
    max: u8,
) -> Result<(), ValidationError> {
    if !(1..=max).contains(&mask) {
        return Err(ValidationError::new(
            field,
            format!("must be between 1 and {max}"),
        ));
    }
    for cidr in cluster_network {
        let net = parse_cidr("spec.clusterNetwork", cidr)?;
        if matches!(net, IpNet::V6(_)) != v6 {
            continue;
        }
        if net.prefix_len() >= mask {
            return Err(ValidationError::new(
                field,
                format!(
                    "must be longer than the clusterNetwork prefix /{} to carve per-node blocks (got /{mask})",
                    net.prefix_len()
                ),
            ));
        }
        if v6 && mask - net.prefix_len() > MAX_IPV6_MASK_DIFF {
            return Err(ValidationError::new(
                field,
                format!(
                    "/{mask} is more than {MAX_IPV6_MASK_DIFF} bits longer than the clusterNetwork prefix /{} — use a longer pool or a shorter mask",
                    net.prefix_len()
                ),
            ));
        }
    }
    Ok(())
}

/// Cilium's cidrset allocator limit (`clusterSubnetMaxDiff`).
const MAX_IPV6_MASK_DIFF: u8 = 16;

fn parse_cidr(field: &str, cidr: &str) -> Result<IpNet, ValidationError> {
    cidr.parse::<IpNet>()
        .map_err(|e| ValidationError::new(field, format!("{cidr:?} is not a valid CIDR: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crd::{
        BgpPeer, BgpSpec, CiliumSpec, EncryptionSpec, IpamSpec, LoadBalancerSpec, RoutingSpec,
    };

    fn spec(mode: Mode) -> NetworkSpec {
        NetworkSpec {
            mode,
            cluster_network: vec!["10.244.0.0/16".into()],
            service_network: vec!["10.96.0.0/12".into()],
            cilium: Some(CiliumSpec {
                k8s_service_host: Some("192.168.8.98".into()),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn overlay_is_the_documented_default() {
        let cfg = resolve(&spec(Mode::Overlay)).unwrap();
        assert_eq!(cfg.routing, RoutingMode::Tunnel);
        assert_eq!(cfg.ipam, IpamMode::ClusterPool);
        assert!(cfg.kube_proxy_replacement);
        assert_eq!(cfg.encryption, EncryptionType::None);
        assert!(!cfg.lb_ipam);
        assert_eq!(cfg.announce, Announce::None);
        assert!(!cfg.auto_direct_node_routes);
        assert_eq!(cfg.version, DEFAULT_CILIUM_VERSION);
    }

    #[test]
    fn every_mode_matches_the_readme_table() {
        let native = resolve(&spec(Mode::Native)).unwrap();
        assert_eq!(native.routing, RoutingMode::Native);
        assert!(native.auto_direct_node_routes);
        assert!(!native.lb_ipam);

        let encrypted = resolve(&spec(Mode::Encrypted)).unwrap();
        assert_eq!(encrypted.encryption, EncryptionType::Wireguard);
        assert_eq!(encrypted.routing, RoutingMode::Tunnel);

        let mut bm = spec(Mode::BareMetal);
        bm.cilium.as_mut().unwrap().load_balancer = Some(LoadBalancerSpec {
            pools: Some(vec!["192.168.8.240/28".into()]),
            ..Default::default()
        });
        let bm = resolve(&bm).unwrap();
        assert!(bm.lb_ipam);
        assert_eq!(bm.announce, Announce::L2);
        assert_eq!(bm.routing, RoutingMode::Tunnel);
    }

    #[test]
    fn bgp_mode_defaults_to_native_lb_ipam_and_bgp_announce() {
        let mut s = spec(Mode::Bgp);
        s.cilium.as_mut().unwrap().load_balancer = Some(LoadBalancerSpec {
            pools: Some(vec!["192.168.8.240/28".into()]),
            bgp: Some(BgpSpec {
                local_asn: Some(64512),
                peers: vec![BgpPeer {
                    address: "192.168.8.1".into(),
                    asn: 64512,
                }],
            }),
            ..Default::default()
        });
        let cfg = resolve(&s).unwrap();
        assert_eq!(cfg.routing, RoutingMode::Native);
        assert!(cfg.lb_ipam);
        assert_eq!(cfg.announce, Announce::Bgp);
        assert_eq!(cfg.bgp_local_asn, 64512);
        assert_eq!(cfg.bgp_peers, vec![("192.168.8.1".to_string(), 64512)]);
    }

    #[test]
    fn explicit_fields_override_mode_defaults() {
        let mut s = spec(Mode::Overlay);
        let c = s.cilium.as_mut().unwrap();
        c.routing = Some(RoutingSpec {
            mode: Some(RoutingMode::Native),
        });
        c.kube_proxy_replacement = Some(false);
        c.encryption = Some(EncryptionSpec {
            kind: Some(EncryptionType::Wireguard),
        });
        c.ipam = Some(IpamSpec {
            mode: Some(IpamMode::Kubernetes),
            cluster_pool_ipv4_mask_size: None,
            cluster_pool_ipv6_mask_size: None,
        });
        c.version = Some("v1.20.2".into());

        let cfg = resolve(&s).unwrap();
        assert_eq!(cfg.mode, Mode::Overlay);
        assert_eq!(cfg.routing, RoutingMode::Native);
        assert!(!cfg.kube_proxy_replacement);
        assert_eq!(cfg.encryption, EncryptionType::Wireguard);
        assert_eq!(cfg.ipam, IpamMode::Kubernetes);
        assert_eq!(cfg.version, "v1.20.2");
    }

    const D: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";

    #[test]
    fn the_default_version_resolves_to_pinned_digests_never_a_tag() {
        let pin = crate::pins::lookup(DEFAULT_CILIUM_VERSION).expect("default must be pinned");
        let cfg = resolve(&spec(Mode::Overlay)).unwrap();
        assert_eq!(
            cfg.agent_image,
            format!("quay.io/cilium/cilium@{}", pin.agent)
        );
        assert_eq!(
            cfg.operator_image,
            format!("quay.io/cilium/operator-generic@{}", pin.operator)
        );
        assert_eq!(
            cfg.hubble_relay_image,
            format!("quay.io/cilium/hubble-relay@{}", pin.hubble_relay)
        );
        for i in [
            &cfg.agent_image,
            &cfg.operator_image,
            &cfg.hubble_relay_image,
        ] {
            assert!(crate::pins::is_digest_ref(i), "{i}");
        }

        // A mirror serves the same bytes, so the digest carries over.
        let mut s = spec(Mode::Overlay);
        s.cilium.as_mut().unwrap().registry = Some("mirror.local/cilium".into());
        let cfg = resolve(&s).unwrap();
        assert_eq!(
            cfg.agent_image,
            format!("mirror.local/cilium/cilium@{}", pin.agent)
        );
    }

    #[test]
    fn an_unpinned_version_is_rejected_unless_every_needed_image_is_a_digest() {
        let mut s = spec(Mode::Overlay);
        s.cilium.as_mut().unwrap().version = Some("1.19.6".into());
        assert_eq!(err_field(&s), "spec.cilium.version");

        s.cilium.as_mut().unwrap().images = Some(crate::crd::ImagesSpec {
            agent: Some(format!("quay.io/cilium/cilium@{D}")),
            operator: Some(format!("quay.io/cilium/operator-generic@{D}")),
            hubble_relay: None,
        });
        // Hubble is on by default, so its relay needs a digest too...
        assert_eq!(err_field(&s), "spec.cilium.version");
        // ...and with Hubble off it does not.
        s.cilium.as_mut().unwrap().hubble = Some(crate::crd::HubbleSpec {
            enabled: Some(false),
        });
        let cfg = resolve(&s).unwrap();
        assert_eq!(cfg.version, "1.19.6");
        assert_eq!(cfg.agent_image, format!("quay.io/cilium/cilium@{D}"));
        assert_eq!(cfg.hubble_relay_image, "");
    }

    #[test]
    fn an_image_override_must_be_a_digest_and_wins_over_the_pin() {
        let mut s = spec(Mode::Overlay);
        s.cilium.as_mut().unwrap().images = Some(crate::crd::ImagesSpec {
            agent: Some("quay.io/cilium/cilium:v1.20.2".into()),
            ..Default::default()
        });
        assert_eq!(err_field(&s), "spec.cilium.images.agent");

        s.cilium.as_mut().unwrap().images = Some(crate::crd::ImagesSpec {
            operator: Some(format!("registry.internal/op@{D}")),
            ..Default::default()
        });
        let cfg = resolve(&s).unwrap();
        assert_eq!(cfg.operator_image, format!("registry.internal/op@{D}"));
        assert!(cfg.agent_image.starts_with("quay.io/cilium/cilium@sha256:"));
    }

    #[test]
    fn hubble_is_on_unless_switched_off() {
        assert!(resolve(&spec(Mode::Overlay)).unwrap().hubble);
        let mut s = spec(Mode::Overlay);
        s.cilium.as_mut().unwrap().hubble = Some(crate::crd::HubbleSpec {
            enabled: Some(false),
        });
        assert!(!resolve(&s).unwrap().hubble);
    }

    fn err_field(s: &NetworkSpec) -> String {
        resolve(s).unwrap_err().field
    }

    #[test]
    fn rejects_missing_or_malformed_networks() {
        let mut s = spec(Mode::Overlay);
        s.cluster_network.clear();
        assert_eq!(err_field(&s), "spec.clusterNetwork");

        let mut s = spec(Mode::Overlay);
        s.cluster_network = vec!["not-a-cidr".into()];
        assert_eq!(err_field(&s), "spec.clusterNetwork");

        let mut s = spec(Mode::Overlay);
        s.service_network.clear();
        assert_eq!(err_field(&s), "spec.serviceNetwork");
    }

    fn with_networks(pods: &[&str], services: &[&str]) -> NetworkSpec {
        let mut s = spec(Mode::Overlay);
        s.cluster_network = pods.iter().map(|c| c.to_string()).collect();
        s.service_network = services.iter().map(|c| c.to_string()).collect();
        s
    }

    #[test]
    fn dual_stack_and_ipv6_only_resolve() {
        let cfg = resolve(&with_networks(
            &["10.244.0.0/16", "fd00:10:244::/104"],
            &["10.96.0.0/12", "fd00:10:96::/112"],
        ))
        .unwrap();
        assert!(cfg.ipv4() && cfg.ipv6());
        assert_eq!(cfg.pod_cidrs(true), ["fd00:10:244::/104"]);
        assert_eq!(cfg.cluster_pool_ipv6_mask_size, 120);

        let cfg = resolve(&with_networks(
            &["fd00:10:244::/104"],
            &["fd00:10:96::/112"],
        ))
        .unwrap();
        assert!(!cfg.ipv4() && cfg.ipv6());
    }

    #[test]
    fn pods_and_services_must_cover_the_same_families() {
        let s = with_networks(&["10.244.0.0/16", "fd00:10:244::/104"], &["10.96.0.0/12"]);
        assert_eq!(err_field(&s), "spec.serviceNetwork");
        let s = with_networks(&["10.244.0.0/16"], &["10.96.0.0/12", "fd00:10:96::/112"]);
        assert_eq!(err_field(&s), "spec.serviceNetwork");
    }

    #[test]
    fn the_ipv6_node_mask_is_checked_against_the_ipv6_pool_only() {
        // An IPv6 pool never trips the IPv4 mask (it used to: #45).
        let mut s = with_networks(
            &["10.244.0.0/16", "fd00:10:244::/104"],
            &["10.96.0.0/12", "fd00:10:96::/112"],
        );
        assert!(resolve(&s).is_ok());

        // /64 with the default /120: 56 bits more than the allocator takes.
        s.cluster_network[1] = "fd00:10:244::/64".into();
        assert_eq!(err_field(&s), "spec.cilium.ipam.clusterPoolIPv6MaskSize");
        // ... fixed by a mask within 16 bits.
        s.cilium.as_mut().unwrap().ipam = Some(IpamSpec {
            cluster_pool_ipv6_mask_size: Some(80),
            ..Default::default()
        });
        assert!(resolve(&s).is_ok());

        // Not longer than the pool, or out of range.
        for bad in [64, 0, 129] {
            s.cilium.as_mut().unwrap().ipam = Some(IpamSpec {
                cluster_pool_ipv6_mask_size: Some(bad),
                ..Default::default()
            });
            assert_eq!(
                err_field(&s),
                "spec.cilium.ipam.clusterPoolIPv6MaskSize",
                "/{bad}"
            );
        }

        // The kubernetes IPAM takes node podCIDRs as given: no mask to check.
        s.cilium.as_mut().unwrap().ipam = Some(IpamSpec {
            mode: Some(IpamMode::Kubernetes),
            cluster_pool_ipv6_mask_size: Some(0),
            ..Default::default()
        });
        assert!(resolve(&s).is_ok());
    }

    #[test]
    fn rejects_apiserver_endpoint_omission() {
        let mut s = spec(Mode::Overlay);
        s.cilium.as_mut().unwrap().k8s_service_host = None;
        assert_eq!(err_field(&s), "spec.cilium.k8sServiceHost");
    }

    #[test]
    fn rejects_node_mask_that_cannot_carve_the_pod_cidr() {
        let mut s = spec(Mode::Overlay);
        s.cilium.as_mut().unwrap().ipam = Some(IpamSpec {
            mode: None,
            cluster_pool_ipv4_mask_size: Some(16),
            cluster_pool_ipv6_mask_size: None,
        });
        assert_eq!(err_field(&s), "spec.cilium.ipam.clusterPoolIPv4MaskSize");
    }

    #[test]
    fn rejects_announcing_without_lb_ipam_and_bgp_over_tunnel() {
        let mut s = spec(Mode::Overlay);
        s.cilium.as_mut().unwrap().load_balancer = Some(LoadBalancerSpec {
            ipam: Some(false),
            announce: Some(Announce::L2),
            ..Default::default()
        });
        assert_eq!(err_field(&s), "spec.cilium.loadBalancer.announce");

        // bgp announce forced on top of the overlay mode's tunnel datapath
        let mut s = spec(Mode::Overlay);
        s.cilium.as_mut().unwrap().load_balancer = Some(LoadBalancerSpec {
            ipam: Some(true),
            pools: Some(vec!["192.168.8.240/28".into()]),
            announce: Some(Announce::Bgp),
            bgp: Some(BgpSpec {
                local_asn: Some(64512),
                peers: vec![BgpPeer {
                    address: "192.168.8.1".into(),
                    asn: 64512,
                }],
            }),
        });
        assert_eq!(err_field(&s), "spec.cilium.routing.mode");
    }

    #[test]
    fn rejects_bgp_without_peers_and_lb_ipam_without_pools() {
        let mut s = spec(Mode::Bgp);
        s.cilium.as_mut().unwrap().load_balancer = Some(LoadBalancerSpec {
            pools: Some(vec!["192.168.8.240/28".into()]),
            bgp: Some(BgpSpec {
                local_asn: Some(64512),
                peers: vec![],
            }),
            ..Default::default()
        });
        assert_eq!(err_field(&s), "spec.cilium.loadBalancer.bgp.peers");

        // bgp mode turns LB-IPAM on by default, so omitting pools must fail
        let s = spec(Mode::Bgp);
        assert_eq!(err_field(&s), "spec.cilium.loadBalancer.pools");
    }

    #[test]
    fn ipsec_is_accepted_now_that_its_keyfile_is_managed() {
        // #43 took ipsec out while nothing created its keyfile; src/ipsec.rs
        // now keeps the Secret, so it resolves like wireguard (#44).
        let mut s = spec(Mode::Overlay);
        s.cilium.as_mut().unwrap().encryption = Some(EncryptionSpec {
            kind: Some(EncryptionType::Ipsec),
        });
        assert_eq!(resolve(&s).unwrap().encryption, EncryptionType::Ipsec);
        assert_eq!(
            serde_json::from_str::<EncryptionType>("\"ipsec\"").unwrap(),
            EncryptionType::Ipsec
        );
    }

    #[test]
    fn envoy_is_off_by_default_and_versioned_independently_of_cilium() {
        let cfg = resolve(&spec(Mode::Overlay)).unwrap();
        assert!(!cfg.envoy);

        let mut s = spec(Mode::Overlay);
        s.cilium.as_mut().unwrap().envoy = Some(crate::crd::EnvoySpec {
            enabled: Some(true),
            image: None,
        });
        let cfg = resolve(&s).unwrap();
        assert!(cfg.envoy);
        // The envoy tag is its own thing — deriving it from spec.cilium.version
        // would produce a tag that does not exist.
        assert_eq!(
            cfg.envoy_image,
            format!("{DEFAULT_REGISTRY}/cilium-envoy:{DEFAULT_ENVOY_TAG}")
        );
        assert!(!cfg.envoy_image.contains(&cfg.version));

        // A mirrored registry carries the envoy image too.
        let mut s2 = s.clone();
        s2.cilium.as_mut().unwrap().registry = Some("mirror.local/cilium".into());
        assert!(resolve(&s2)
            .unwrap()
            .envoy_image
            .starts_with("mirror.local/cilium/cilium-envoy:"));

        // ...and a full override wins outright.
        s.cilium.as_mut().unwrap().envoy = Some(crate::crd::EnvoySpec {
            enabled: Some(true),
            image: Some("registry.internal/envoy:pinned".into()),
        });
        assert_eq!(
            resolve(&s).unwrap().envoy_image,
            "registry.internal/envoy:pinned"
        );
    }

    #[test]
    fn cluster_identity_defaults_and_is_bounded() {
        let cfg = resolve(&spec(Mode::Overlay)).unwrap();
        assert_eq!(cfg.cluster_name, "default");
        assert_eq!(cfg.cluster_id, 0);

        let mut s = spec(Mode::Overlay);
        s.cilium.as_mut().unwrap().cluster_name = Some("g8".into());
        s.cilium.as_mut().unwrap().cluster_id = Some(7);
        let cfg = resolve(&s).unwrap();
        assert_eq!(cfg.cluster_name, "g8");
        assert_eq!(cfg.cluster_id, 7);

        // ClusterMesh caps the id at 255.
        let mut s = spec(Mode::Overlay);
        s.cilium.as_mut().unwrap().cluster_id = Some(256);
        assert_eq!(err_field(&s), "spec.cilium.clusterID");

        let mut s = spec(Mode::Overlay);
        s.cilium.as_mut().unwrap().cluster_name = Some("  ".into());
        assert_eq!(err_field(&s), "spec.cilium.clusterName");
    }
}
