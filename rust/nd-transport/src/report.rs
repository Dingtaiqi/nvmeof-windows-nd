// SPDX-License-Identifier: Apache-2.0

use crate::ffi::ND2_ADAPTER_INFO;
use serde_json::{json, Value};
use std::net::SocketAddr;

fn addr_text(address: SocketAddr) -> String {
    let host = match address {
        SocketAddr::V4(v4) => v4.ip().to_string(),
        SocketAddr::V6(v6) => {
            let ip = v6.ip();
            let scope = if (ip.segments()[0] & 0xffc0) == 0xfe80 && v6.scope_id() != 0 {
                format!("%{}", v6.scope_id())
            } else {
                String::new()
            };
            format!("[{ip}{scope}]")
        }
    };
    if address.port() == 0 {
        host
    } else {
        format!("{host}:{}", address.port())
    }
}

pub fn adapter(address: SocketAddr, info: &ND2_ADAPTER_INFO) -> Value {
    let data_resources = info.MaxRegistrationSize > 0
        && info.MaxTransferLength > 0
        && info.MaxCompletionQueueDepth > 0;
    let send_receive = data_resources
        && info.MaxInitiatorSge > 0
        && info.MaxReceiveSge > 0
        && info.MaxInitiatorQueueDepth > 0
        && info.MaxReceiveQueueDepth > 0;
    let outbound_read = data_resources
        && info.MaxReadSge > 0
        && info.MaxInitiatorQueueDepth > 0
        && info.MaxOutboundReadLimit > 0;
    let inbound_read = info.MaxRegistrationSize > 0 && info.MaxInboundReadLimit > 0;
    let notes = if outbound_read && inbound_read {
        Vec::new()
    } else {
        vec![format!(
            "F5 diagnostic: one-sided read prerequisites not met (outbound_read={outbound_read}, inbound_read={inbound_read})"
        )]
    };
    json!({
        "address": addr_text(address),
        "sdk": {
            "InfoVersion": info.InfoVersion, "VendorId": info.VendorId, "DeviceId": info.DeviceId,
            "AdapterId": format!("{:016x}", info.AdapterId),
            "MaxRegistrationSize": info.MaxRegistrationSize, "MaxWindowSize": info.MaxWindowSize,
            "MaxInitiatorSge": info.MaxInitiatorSge, "MaxReceiveSge": info.MaxReceiveSge,
            "MaxReadSge": info.MaxReadSge, "MaxTransferLength": info.MaxTransferLength,
            "MaxInlineDataSize": info.MaxInlineDataSize,
            "MaxInboundReadLimit": info.MaxInboundReadLimit,
            "MaxOutboundReadLimit": info.MaxOutboundReadLimit,
            "MaxReceiveQueueDepth": info.MaxReceiveQueueDepth,
            "MaxInitiatorQueueDepth": info.MaxInitiatorQueueDepth,
            "MaxSharedReceiveQueueDepth": info.MaxSharedReceiveQueueDepth,
            "MaxCompletionQueueDepth": info.MaxCompletionQueueDepth,
            "InlineRequestThreshold": info.InlineRequestThreshold,
            "LargeRequestThreshold": info.LargeRequestThreshold,
            "MaxCallerData": info.MaxCallerData, "MaxCalleeData": info.MaxCalleeData,
            "AdapterFlags": info.AdapterFlags,
        },
        "prerequisites": {
            "send_receive": send_receive,
            "outbound_read": outbound_read,
            "inbound_read": inbound_read,
        },
        "notes": notes,
    })
}

pub fn inventory(addresses: Vec<Value>, errors: Vec<Value>) -> Value {
    let status = if addresses.is_empty() && errors.is_empty() {
        "empty"
    } else if addresses.is_empty() {
        "error"
    } else if errors.is_empty() {
        "complete"
    } else {
        "partial"
    };
    json!({
        "schema_version": 1,
        "transport": "networkdirect-v2",
        "status": status,
        "addresses": addresses,
        "errors": errors,
    })
}

fn num(map: &Value, key: &str) -> String {
    map.get(key)
        .map(Value::to_string)
        .unwrap_or_else(|| "?".into())
}

fn hex(map: &Value, key: &str, width: usize) -> String {
    map.get(key)
        .and_then(Value::as_u64)
        .map(|v| format!("0x{v:0width$x}"))
        .unwrap_or_else(|| "?".into())
}

fn boolean(value: &Value) -> &'static str {
    match value.as_bool() {
        Some(true) => "true",
        Some(false) => "false",
        None => "?",
    }
}

pub fn print_human(report: &Value) -> String {
    let status = report["status"].as_str().unwrap_or("unknown");
    let transport = report["transport"].as_str().unwrap_or("unknown");
    let schema = report["schema_version"].as_u64().unwrap_or(0);
    let addresses = report["addresses"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let errors = report["errors"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut out = format!("{transport} inventory (schema {schema}): {status}\n");
    out.push_str(&format!(
        "addresses: {}  errors: {}\n",
        addresses.len(),
        errors.len()
    ));
    for item in addresses {
        let sdk = &item["sdk"];
        let p = &item["prerequisites"];
        out.push_str(&format!("\n{}\n", item["address"].as_str().unwrap_or("?")));
        out.push_str(&format!(
            "  vendor={} device={} adapter_id={}\n",
            hex(sdk, "VendorId", 4),
            hex(sdk, "DeviceId", 4),
            sdk["AdapterId"].as_str().unwrap_or("?")
        ));
        out.push_str(&format!("  limits: MaxTransferLength={} MaxInlineDataSize={} MaxInitiatorSge={} MaxReceiveSge={} MaxReadSge={}\n", num(sdk, "MaxTransferLength"), num(sdk, "MaxInlineDataSize"), num(sdk, "MaxInitiatorSge"), num(sdk, "MaxReceiveSge"), num(sdk, "MaxReadSge")));
        out.push_str(&format!(
            "  read: MaxInboundReadLimit={} MaxOutboundReadLimit={}\n",
            num(sdk, "MaxInboundReadLimit"),
            num(sdk, "MaxOutboundReadLimit")
        ));
        out.push_str(&format!("  queues: MaxReceiveQueueDepth={} MaxInitiatorQueueDepth={} MaxSharedReceiveQueueDepth={} MaxCompletionQueueDepth={}\n", num(sdk, "MaxReceiveQueueDepth"), num(sdk, "MaxInitiatorQueueDepth"), num(sdk, "MaxSharedReceiveQueueDepth"), num(sdk, "MaxCompletionQueueDepth")));
        out.push_str(&format!("  memory: MaxRegistrationSize={} MaxWindowSize={}  private_data: MaxCallerData={} MaxCalleeData={}\n", num(sdk, "MaxRegistrationSize"), num(sdk, "MaxWindowSize"), num(sdk, "MaxCallerData"), num(sdk, "MaxCalleeData")));
        out.push_str(&format!("  thresholds: InlineRequestThreshold={} LargeRequestThreshold={}  info_version={} flags={}\n", num(sdk, "InlineRequestThreshold"), num(sdk, "LargeRequestThreshold"), num(sdk, "InfoVersion"), hex(sdk, "AdapterFlags", 8)));
        out.push_str(&format!(
            "  prerequisites: send_receive={} outbound_read={} inbound_read={}\n",
            boolean(&p["send_receive"]),
            boolean(&p["outbound_read"]),
            boolean(&p["inbound_read"])
        ));
        for note in item["notes"].as_array().into_iter().flatten() {
            out.push_str(&format!("  note: {}\n", note.as_str().unwrap_or("")));
        }
    }
    for error in errors {
        out.push_str(&format!("  error: {error}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffi::ND_VERSION_2;

    fn profile(read_sge: u32, inbound_read: u32, outbound_read: u32) -> ND2_ADAPTER_INFO {
        ND2_ADAPTER_INFO {
            InfoVersion: ND_VERSION_2,
            VendorId: 0x02c9,
            DeviceId: 0x1007,
            AdapterId: 0x0123_4567_89ab_cdef,
            MaxRegistrationSize: 0xffff_ffff_ffff,
            MaxWindowSize: 0,
            MaxInitiatorSge: 32,
            MaxReceiveSge: 32,
            MaxReadSge: read_sge,
            MaxTransferLength: 1 << 20,
            MaxInlineDataSize: 64,
            MaxInboundReadLimit: inbound_read,
            MaxOutboundReadLimit: outbound_read,
            MaxReceiveQueueDepth: 16_351,
            MaxInitiatorQueueDepth: 16_351,
            MaxSharedReceiveQueueDepth: 0,
            MaxCompletionQueueDepth: 4_194_303,
            InlineRequestThreshold: 0,
            LargeRequestThreshold: 0,
            MaxCallerData: 56,
            MaxCalleeData: 148,
            AdapterFlags: 0x1_0009,
        }
    }

    fn address() -> SocketAddr {
        SocketAddr::from(([192, 168, 100, 2], 0))
    }

    #[test]
    fn usb4_two_sided_profile_flags_read_gap() {
        let report = adapter(address(), &profile(0, 0, 0));
        assert_eq!(report["address"].as_str(), Some("192.168.100.2"));
        assert_eq!(
            report["prerequisites"]["send_receive"].as_bool(),
            Some(true)
        );
        assert_eq!(
            report["prerequisites"]["outbound_read"].as_bool(),
            Some(false)
        );
        assert_eq!(
            report["prerequisites"]["inbound_read"].as_bool(),
            Some(false)
        );
        assert_eq!(report["notes"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn advertised_read_credits_cannot_replace_registration_capacity() {
        let mut info = profile(1, 1, 1);
        info.MaxRegistrationSize = 0;
        let prerequisites = &adapter(address(), &info)["prerequisites"];
        for kind in ["send_receive", "outbound_read", "inbound_read"] {
            assert_eq!(prerequisites[kind], false, "{kind}");
        }
    }

    #[test]
    fn connectx_profile_reports_read_sge_and_limits() {
        let report = adapter(address(), &profile(32, 16, 128));
        assert_eq!(
            report["sdk"]["AdapterId"].as_str(),
            Some("0123456789abcdef")
        );
        assert_eq!(report["sdk"]["MaxTransferLength"].as_u64(), Some(1 << 20));
        assert_eq!(report["sdk"]["MaxReadSge"].as_u64(), Some(32));
        assert_eq!(report["sdk"]["MaxInboundReadLimit"].as_u64(), Some(16));
        assert_eq!(report["sdk"]["MaxOutboundReadLimit"].as_u64(), Some(128));
        assert_eq!(
            report["prerequisites"]["send_receive"].as_bool(),
            Some(true)
        );
        assert_eq!(
            report["prerequisites"]["outbound_read"].as_bool(),
            Some(true)
        );
        assert_eq!(
            report["prerequisites"]["inbound_read"].as_bool(),
            Some(true)
        );
        assert_eq!(report["notes"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn inventory_status_and_link_local_scope() {
        assert_eq!(inventory(vec![], vec![])["status"].as_str(), Some("empty"));
        assert_eq!(
            inventory(vec![json!({})], vec![])["status"].as_str(),
            Some("complete")
        );
        assert_eq!(
            inventory(vec![json!({})], vec![json!("error")])["status"].as_str(),
            Some("partial")
        );
        assert_eq!(
            inventory(vec![], vec![json!("error")])["status"].as_str(),
            Some("error")
        );
        let address = SocketAddr::V6(std::net::SocketAddrV6::new(
            std::net::Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 1),
            0,
            0,
            7,
        ));
        assert_eq!(addr_text(address), "[fe80::1%7]");
    }
}
