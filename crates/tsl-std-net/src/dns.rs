//! Async DNS resolution backed by `tokio::net::lookup_host` (`dns.lookup`) and
//! `hickory-resolver` (`resolve4`, `resolve6`, `resolveMx`, `resolveTxt`,
//! `resolveSrv`, `resolveCname`, `resolveNs`, `resolvePtr`, `resolveSoa`,
//! `resolveCaa`, `reverse`).

use std::net::IpAddr;

use hickory_resolver::{
    config::{ResolverConfig, ResolverOpts},
    proto::rr::RecordType,
    TokioAsyncResolver,
};
use serde_json::json;
use tsl_native::HostError;

pub async fn dns_lookup(hostname: String, family: i32) -> Result<Vec<String>, HostError> {
    let addrs = tokio::net::lookup_host((hostname.as_str(), 0u16))
        .await
        .map_err(|e| HostError::msg(format!("ENOTFOUND {hostname}: {e}")))?;
    let mut out = Vec::new();
    for sa in addrs {
        let ip = sa.ip();
        let fam = match ip {
            IpAddr::V4(_) => 4,
            IpAddr::V6(_) => 6,
        };
        if family != 0 && family != fam {
            continue;
        }
        let ip_str = ip.to_string();
        if !out.as_chunks::<2>().0.iter().any(|p| p[0] == ip_str) {
            out.push(ip_str);
            out.push(fam.to_string());
        }
    }
    if out.is_empty() {
        return Err(HostError::msg(format!("ENOTFOUND {hostname}")));
    }
    Ok(out)
}

fn make_resolver() -> TokioAsyncResolver {
    TokioAsyncResolver::tokio_from_system_conf().unwrap_or_else(|_| {
        TokioAsyncResolver::tokio(ResolverConfig::default(), ResolverOpts::default())
    })
}

/// Resolves DNS records using `hickory-resolver` and returns a JSON string
/// shaped identically to Node.js `dns.resolve(hostname, rrtype)`.
pub async fn dns_resolve(hostname: String, rrtype: String) -> Result<String, HostError> {
    let rt = rrtype.to_ascii_uppercase();
    // Fast-path localhost for A / AAAA so offline loopback tests always
    // succeed.
    if hostname.eq_ignore_ascii_case("localhost") {
        if rt == "A" {
            return Ok(json!(["127.0.0.1"]).to_string());
        }
        if rt == "AAAA" {
            return Ok(json!(["::1"]).to_string());
        }
    }
    let resolver = make_resolver();
    match rt.as_str() {
        "A" => {
            let res = resolver
                .ipv4_lookup(&hostname)
                .await
                .map_err(|e| HostError::msg(format!("queryA ENOTFOUND {hostname}: {e}")))?;
            let list: Vec<String> = res.iter().map(|ip| ip.to_string()).collect();
            Ok(json!(list).to_string())
        }
        "AAAA" => {
            let res = resolver
                .ipv6_lookup(&hostname)
                .await
                .map_err(|e| HostError::msg(format!("queryAaaa ENOTFOUND {hostname}: {e}")))?;
            let list: Vec<String> = res.iter().map(|ip| ip.to_string()).collect();
            Ok(json!(list).to_string())
        }
        "MX" => {
            let res = resolver
                .mx_lookup(&hostname)
                .await
                .map_err(|e| HostError::msg(format!("queryMx ENOTFOUND {hostname}: {e}")))?;
            let list: Vec<_> = res
                .iter()
                .map(|mx| {
                    json!({
                        "exchange": mx.exchange().to_string().trim_end_matches('.'),
                        "priority": mx.preference(),
                    })
                })
                .collect();
            Ok(json!(list).to_string())
        }
        "TXT" => {
            let res = resolver
                .txt_lookup(&hostname)
                .await
                .map_err(|e| HostError::msg(format!("queryTxt ENOTFOUND {hostname}: {e}")))?;
            let list: Vec<Vec<String>> = res
                .iter()
                .map(|txt| {
                    txt.txt_data()
                        .iter()
                        .map(|b| String::from_utf8_lossy(b).into_owned())
                        .collect()
                })
                .collect();
            Ok(json!(list).to_string())
        }
        "SRV" => {
            let res = resolver
                .srv_lookup(&hostname)
                .await
                .map_err(|e| HostError::msg(format!("querySrv ENOTFOUND {hostname}: {e}")))?;
            let list: Vec<_> = res
                .iter()
                .map(|srv| {
                    json!({
                        "name": srv.target().to_string().trim_end_matches('.'),
                        "port": srv.port(),
                        "priority": srv.priority(),
                        "weight": srv.weight(),
                    })
                })
                .collect();
            Ok(json!(list).to_string())
        }
        "CNAME" => {
            let res = resolver
                .lookup(&hostname, RecordType::CNAME)
                .await
                .map_err(|e| HostError::msg(format!("queryCname ENOTFOUND {hostname}: {e}")))?;
            let list: Vec<String> = res
                .iter()
                .map(|r| r.to_string().trim_end_matches('.').to_string())
                .collect();
            Ok(json!(list).to_string())
        }
        "NS" => {
            let res = resolver
                .ns_lookup(&hostname)
                .await
                .map_err(|e| HostError::msg(format!("queryNs ENOTFOUND {hostname}: {e}")))?;
            let list: Vec<String> = res
                .iter()
                .map(|ns| ns.to_string().trim_end_matches('.').to_string())
                .collect();
            Ok(json!(list).to_string())
        }
        "PTR" => {
            let res = resolver
                .lookup(&hostname, RecordType::PTR)
                .await
                .map_err(|e| HostError::msg(format!("queryPtr ENOTFOUND {hostname}: {e}")))?;
            let list: Vec<String> = res
                .iter()
                .map(|r| r.to_string().trim_end_matches('.').to_string())
                .collect();
            Ok(json!(list).to_string())
        }
        "SOA" => {
            let res = resolver
                .soa_lookup(&hostname)
                .await
                .map_err(|e| HostError::msg(format!("querySoa ENOTFOUND {hostname}: {e}")))?;
            let soa = res
                .iter()
                .next()
                .ok_or_else(|| HostError::msg(format!("querySoa ENODATA {hostname}")))?;
            Ok(json!({
                "nsname": soa.mname().to_string().trim_end_matches('.'),
                "hostmaster": soa.rname().to_string().trim_end_matches('.'),
                "serial": soa.serial(),
                "refresh": soa.refresh(),
                "retry": soa.retry(),
                "expire": soa.expire(),
                "minttl": soa.minimum(),
            })
            .to_string())
        }
        "CAA" => {
            let res = resolver
                .lookup(&hostname, RecordType::CAA)
                .await
                .map_err(|e| HostError::msg(format!("queryCaa ENOTFOUND {hostname}: {e}")))?;
            let list: Vec<_> = res
                .iter()
                .filter_map(|r| r.as_caa())
                .map(|caa| {
                    json!({
                        "critical": if caa.issuer_critical() { 128 } else { 0 },
                        "tag": caa.tag().as_str(),
                        "value": caa.value().to_string(),
                    })
                })
                .collect();
            Ok(json!(list).to_string())
        }
        _ => Err(HostError::type_error(format!(
            "Unsupported DNS rrtype: {rrtype}"
        ))),
    }
}

pub async fn dns_reverse(ip_str: String) -> Result<Vec<String>, HostError> {
    let ip: IpAddr = ip_str
        .parse()
        .map_err(|e| HostError::type_error(format!("Invalid IP address '{ip_str}': {e}")))?;
    let resolver = make_resolver();
    let res = resolver
        .reverse_lookup(ip)
        .await
        .map_err(|e| HostError::msg(format!("getHostByAddr ENOTFOUND {ip_str}: {e}")))?;
    Ok(res
        .iter()
        .map(|name| name.to_string().trim_end_matches('.').to_string())
        .collect())
}
