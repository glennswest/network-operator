//! Per-node physical NIC settings. A `NodeDevice` is named for its Node; the
//! existing host-networked node agent applies it on startup, changes and each
//! resync, then writes the result to the resource's status.

use std::path::Path;

use kube::api::Api;
use kube::{Client, CustomResource, ResourceExt};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::vlan::netlink::{self, Netlink};

#[derive(CustomResource, Clone, Debug, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[kube(
    group = "network.storm.io",
    version = "v1",
    kind = "NodeDevice",
    plural = "nodedevices",
    status = "NodeDeviceStatus",
    derive = "Default",
    derive = "PartialEq"
)]
#[serde(rename_all = "camelCase")]
pub struct NodeDeviceSpec {
    /// Physical interfaces on this node. An absent entry leaves that link alone.
    #[serde(default)]
    pub devices: Vec<DeviceSpec>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceSpec {
    pub name: String,
    /// Absent leaves the kernel's existing limits alone. `auto` uses the
    /// driver's TSO maximum; explicit sizes are bytes, for both IP families.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub big_tcp: Option<BigTcp>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(untagged)]
pub enum BigTcp {
    Auto(String),
    Sizes { gso: u32, gro: u32 },
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NodeDeviceStatus {
    #[serde(default)]
    pub observed_generation: i64,
    #[serde(default)]
    pub devices: Vec<DeviceStatus>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceStatus {
    pub name: String,
    pub ready: bool,
    pub reason: String,
}

const LEGACY_MAX: u32 = 65536;
// Both GRO_MAX_SIZE and GSO_MAX_SIZE are 8 * 65535 in netdevice.h.
const BIG_MAX: u32 = 524280;

/// Validate a request against the driver's reported TSO limit before writing
/// any of the four link attributes. `None` means this interface is unmanaged.
pub fn desired(
    request: Option<&BigTcp>,
    tso_max: Option<u32>,
) -> Result<Option<(u32, u32)>, String> {
    let Some(request) = request else {
        return Ok(None);
    };
    let tso = tso_max.ok_or("driver did not report tso_max_size")?;
    if tso <= LEGACY_MAX {
        return Err(format!("driver tso_max_size {tso} cannot carry BIG TCP"));
    }
    let (gso, gro) = match request {
        BigTcp::Auto(mode) if mode == "auto" => (tso.min(BIG_MAX), tso.min(BIG_MAX)),
        BigTcp::Auto(mode) => return Err(format!("bigTcp mode {mode:?} is invalid; use auto")),
        BigTcp::Sizes { gso, gro } => (*gso, *gro),
    };
    if !(LEGACY_MAX + 1..=BIG_MAX).contains(&gso) || !(LEGACY_MAX + 1..=BIG_MAX).contains(&gro) {
        return Err(format!(
            "BIG TCP sizes must be 65537..={BIG_MAX} bytes (gso={gso}, gro={gro})"
        ));
    }
    if gso > tso || gro > tso {
        return Err(format!(
            "requested gso={gso} gro={gro} exceeds driver tso_max_size {tso}"
        ));
    }
    Ok(Some((gso, gro)))
}

/// Apply one NodeDevice on this node, using host sysfs and rtnetlink. A bad
/// device does not prevent other devices from being configured.
pub fn apply(sys: &Path, resource: &NodeDevice) -> NodeDeviceStatus {
    let mut out = NodeDeviceStatus {
        observed_generation: resource.metadata.generation.unwrap_or(0),
        ..Default::default()
    };
    let mut seen = std::collections::BTreeSet::new();
    for device in &resource.spec.devices {
        let result = if !seen.insert(&device.name) {
            Err("duplicate device name".to_string())
        } else {
            apply_one(sys, device)
        };
        out.devices.push(match result {
            Ok(reason) => DeviceStatus {
                name: device.name.clone(),
                ready: true,
                reason,
            },
            Err(reason) => DeviceStatus {
                name: device.name.clone(),
                ready: false,
                reason,
            },
        });
    }
    out
}

fn apply_one(sys: &Path, device: &DeviceSpec) -> Result<String, String> {
    if device.big_tcp.is_none() {
        return Ok("unmanaged".to_string());
    }
    // A slash or dot path must never escape sysfs. Also reject virtual links:
    // only a real NIC with a driver is a device setting target.
    if device.name.is_empty()
        || device.name.len() > 15
        || device.name.starts_with('.')
        || device.name.contains("..")
        || !device
            .name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
    {
        return Err("invalid interface name".to_string());
    }
    if !sys.join(&device.name).join("device").exists() {
        return Err("interface is absent or is not a physical NIC".to_string());
    }
    let index = netlink::ifindex(sys, &device.name).map_err(|e| format!("ifindex: {e}"))?;
    let mut nl = Netlink::open().map_err(|e| format!("netlink: {e}"))?;
    let limits = nl
        .link_limits(index)
        .map_err(|e| format!("link limits: {e}"))?;
    let (gso, gro) =
        desired(device.big_tcp.as_ref(), limits.tso_max_size)?.expect("big_tcp is present");
    if limits.gso_max_size == Some(gso)
        && limits.gro_max_size == Some(gro)
        && limits.gso_ipv4_max_size == Some(gso)
        && limits.gro_ipv4_max_size == Some(gro)
    {
        return Ok(format!("BIG TCP active: gso={gso} gro={gro}"));
    }
    nl.set_big_tcp(index, gso, gro)
        .map_err(|e| format!("setting BIG TCP: {e}"))?;
    let after = nl
        .link_limits(index)
        .map_err(|e| format!("verifying BIG TCP: {e}"))?;
    if after.gso_max_size != Some(gso)
        || after.gro_max_size != Some(gro)
        || after.gso_ipv4_max_size != Some(gso)
        || after.gro_ipv4_max_size != Some(gro)
    {
        return Err(format!(
            "kernel limits differ from requested gso={gso} gro={gro}: {after:?}"
        ));
    }
    Ok(format!("BIG TCP active: gso={gso} gro={gro}"))
}

/// The agent owns the status of the resource named for its node. A GET before
/// and after each pass avoids a write/watch loop when nothing has changed.
pub async fn reconcile(client: &Client, node: &str, sys: &Path) -> Result<(), kube::Error> {
    let api: Api<NodeDevice> = Api::all(client.clone());
    let Some(resource) = api.get_opt(node).await? else {
        return Ok(());
    };
    let local = resource.clone();
    let sys = sys.to_path_buf();
    let next = tokio::task::spawn_blocking(move || apply(&sys, &local))
        .await
        .map_err(|e| kube::Error::SerdeError(serde_json::Error::io(std::io::Error::other(e))))?;
    if resource.status.as_ref() == Some(&next) {
        return Ok(());
    }
    crate::status::write_node_device(client, &resource.name_any(), &next).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_limit_gates_both_modes() {
        assert!(desired(Some(&BigTcp::Auto("auto".into())), Some(65536)).is_err());
        assert_eq!(
            desired(Some(&BigTcp::Auto("auto".into())), Some(196608)).unwrap(),
            Some((196608, 196608))
        );
        assert!(desired(
            Some(&BigTcp::Sizes {
                gso: 262144,
                gro: 196608
            }),
            Some(196608)
        )
        .is_err());
        assert_eq!(desired(None, None).unwrap(), None);
    }
}
