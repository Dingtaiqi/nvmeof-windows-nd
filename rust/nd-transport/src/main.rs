// SPDX-License-Identifier: Apache-2.0
use nd_transport::{bench, discovery, endpoint, report};
use serde_json::{json, Value};
use std::{
    env,
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
    process::ExitCode,
    str::FromStr,
    time::Duration,
};

const HELP: &str = "\
nd-transport - NetworkDirect v2 inventory and Send/Receive measurements
Usage:
  nd-transport probe [--json] [--require] [--local <numeric IP>]
  nd-transport server --local <IPv4> --port <PORT> [options]
  nd-transport client --local <IPv4> --peer <IPv4> --port <PORT> [options]
Options: --mode latency|throughput (default latency), --size 64..1048576 (default 4096),
  --iterations N (default 1000), --warmup N (default 100), --depth N (default 1 latency/16 throughput),
  --timeout-ms N (default 15000), --json; -h/--help. --local takes a numeric IP, including fe80::1%7.
";

fn main() -> ExitCode {
    ExitCode::from(run_cli(env::args().skip(1)))
}
fn run_cli(mut args: impl Iterator<Item = String>) -> u8 {
    let Some(cmd) = args.next() else {
        print!("{HELP}");
        return 2;
    };
    if cmd == "-h" || cmd == "--help" {
        print!("{HELP}");
        return 0;
    }
    let rest: Vec<String> = args.collect();
    if rest.len() == 1 && (rest[0] == "-h" || rest[0] == "--help") {
        print!("{HELP}");
        return 0;
    }
    let result = match cmd.as_str() {
        "probe" => probe(&rest),
        "server" => rdma(bench::Role::Server, &rest),
        "client" => rdma(bench::Role::Client, &rest),
        other => Err(format!("unknown command {other}")),
    };
    result.unwrap_or_else(|error| {
        eprintln!("nd-transport: {error}");
        2
    })
}

fn dup(name: &str) -> String {
    format!("duplicate option {name}")
}
fn value<'a>(args: &'a [String], i: usize, name: &str) -> Result<&'a str, String> {
    args.get(i + 1)
        .filter(|v| !v.starts_with('-'))
        .map(String::as_str)
        .ok_or_else(|| format!("{name} requires a value"))
}
fn num<T: FromStr>(args: &[String], i: usize, name: &str) -> Result<T, String> {
    value(args, i, name)?
        .parse()
        .map_err(|_| format!("{name} requires an integer"))
}
fn set<T>(slot: &mut Option<T>, value: T, name: &str) -> Result<(), String> {
    if slot.is_some() {
        Err(dup(name))
    } else {
        *slot = Some(value);
        Ok(())
    }
}
fn range(v: u64, name: &str, min: u64, max: u64) -> Result<u64, String> {
    if (min..=max).contains(&v) {
        Ok(v)
    } else {
        Err(format!("{name} must be in {min}..={max}"))
    }
}
fn parse_ip(text: &str) -> Option<SocketAddr> {
    let text = text
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(text);
    if let Ok(ip) = text.parse::<IpAddr>() {
        return Some(SocketAddr::new(ip, 0));
    }
    let (ip, scope) = text.rsplit_once('%')?;
    Some(SocketAddr::V6(SocketAddrV6::new(
        ip.parse().ok()?,
        0,
        0,
        scope.parse().ok()?,
    )))
}

#[derive(Default)]
struct Probe {
    json: bool,
    require: bool,
    local: Option<SocketAddr>,
}
fn parse_probe(args: &[String]) -> Result<Probe, String> {
    let mut p = Probe::default();
    let mut i = 0;
    while i < args.len() {
        let step = match args[i].as_str() {
            "--json" => {
                if p.json {
                    return Err(dup("--json"));
                }
                p.json = true;
                1
            }
            "--require" => {
                if p.require {
                    return Err(dup("--require"));
                }
                p.require = true;
                1
            }
            "--local" => {
                if p.local.is_some() {
                    return Err(dup("--local"));
                }
                p.local = Some(
                    parse_ip(value(args, i, "--local")?).ok_or("--local must be a numeric IP")?,
                );
                2
            }
            other => return Err(format!("unexpected argument {other}")),
        };
        i += step;
    }
    Ok(p)
}

fn probe(args: &[String]) -> Result<u8, String> {
    let opts = parse_probe(args)?;
    let report = probe_report(opts.local);
    let status = report["status"].as_str().unwrap_or("error");
    if opts.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
        );
    } else {
        print!("{}", report::print_human(&report));
    }
    for error in report["errors"].as_array().into_iter().flatten() {
        eprintln!("nd-transport probe: {error}");
    }
    if status == "empty" && opts.require {
        eprintln!("nd-transport probe: no NDv2 addresses (--require)");
    }
    let clean =
        status == "complete" || (status == "empty" && !opts.require && opts.local.is_none());
    Ok(if clean { 0 } else { 1 })
}

fn probe_report(want: Option<SocketAddr>) -> Value {
    let runtime = match discovery::Runtime::new() {
        Ok(runtime) => runtime,
        Err(e) => return report::inventory(Vec::new(), vec![json!({"error": e})]),
    };
    let mut addresses = match runtime.addresses() {
        Ok(addresses) => addresses,
        Err(e) => return report::inventory(Vec::new(), vec![json!({"error": e})]),
    };
    if let Some(want) = want {
        addresses.retain(|a| match (*a, want) {
            (SocketAddr::V4(x), SocketAddr::V4(y)) => x.ip() == y.ip(),
            (SocketAddr::V6(x), SocketAddr::V6(y)) => {
                x.ip() == y.ip() && (y.scope_id() == 0 || x.scope_id() == y.scope_id())
            }
            _ => false,
        });
        if addresses.is_empty() {
            return report::inventory(
                Vec::new(),
                vec![json!({"error": format!("no NDv2 address matches {want}")})],
            );
        }
    }
    let (mut ok, mut bad) = (Vec::new(), Vec::new());
    for address in addresses {
        match runtime.open(address).and_then(|adapter| adapter.info()) {
            Ok(info) => ok.push(report::adapter(address, &info)),
            Err(error) => bad.push(json!({"address": address.to_string(), "error": error})),
        }
    }
    report::inventory(ok, bad)
}

struct Run {
    role: bench::Role,
    mode: bench::Mode,
    local: Ipv4Addr,
    peer: Option<Ipv4Addr>,
    port: u16,
    bytes: usize,
    depth: usize,
    iterations: u64,
    warmup: u64,
    timeout_ms: u64,
    json: bool,
}
fn parse_v4(text: &str, name: &str) -> Result<Ipv4Addr, String> {
    let ip: Ipv4Addr = text
        .parse()
        .map_err(|_| format!("{name} must be a numeric IPv4 address"))?;
    if ip.is_unspecified() {
        return Err(format!("{name} must not be unspecified"));
    }
    if ip.is_multicast() {
        return Err(format!("{name} must not be multicast"));
    }
    if ip == Ipv4Addr::BROADCAST {
        return Err(format!("{name} must not be broadcast"));
    }
    Ok(ip)
}
fn parse_run(role: bench::Role, args: &[String]) -> Result<Run, String> {
    let (mut local, mut peer, mut port, mut mode, mut size, mut depth) =
        (None, None, None, None, None, None);
    let (mut iterations, mut warmup, mut timeout, mut json) = (None, None, None, false);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--local" => {
                set(
                    &mut local,
                    parse_v4(value(args, i, "--local")?, "--local")?,
                    "--local",
                )?;
            }
            "--peer" if matches!(role, bench::Role::Client) => {
                set(
                    &mut peer,
                    parse_v4(value(args, i, "--peer")?, "--peer")?,
                    "--peer",
                )?;
            }
            "--peer" => return Err("--peer is only valid for client".into()),
            "--port" => {
                set(&mut port, num(args, i, "--port")?, "--port")?;
            }
            "--mode" => {
                let parsed = match value(args, i, "--mode")? {
                    "latency" => bench::Mode::Latency,
                    "throughput" => bench::Mode::Throughput,
                    _ => return Err("--mode must be latency or throughput".into()),
                };
                set(&mut mode, parsed, "--mode")?;
            }
            "--size" => {
                set(&mut size, num(args, i, "--size")?, "--size")?;
            }
            "--depth" => {
                set(&mut depth, num(args, i, "--depth")?, "--depth")?;
            }
            "--iterations" => {
                set(
                    &mut iterations,
                    num(args, i, "--iterations")?,
                    "--iterations",
                )?;
            }
            "--warmup" => {
                set(&mut warmup, num(args, i, "--warmup")?, "--warmup")?;
            }
            "--timeout-ms" => {
                set(&mut timeout, num(args, i, "--timeout-ms")?, "--timeout-ms")?;
            }
            "--json" => {
                if json {
                    return Err(dup("--json"));
                }
                json = true;
                i += 1;
                continue;
            }
            other => return Err(format!("unexpected argument {other}")),
        }
        i += 2;
    }
    let mode = mode.unwrap_or(bench::Mode::Latency);
    let local = local.ok_or("missing --local")?;
    let port = range(port.ok_or("missing --port")?, "--port", 1, 65535)? as u16;
    let peer = if matches!(role, bench::Role::Client) {
        Some(peer.ok_or("missing --peer")?)
    } else {
        None
    };
    let bytes = range(size.unwrap_or(4096), "--size", 64, 1048576)? as usize;
    let depth = range(
        depth.unwrap_or(if matches!(mode, bench::Mode::Latency) {
            1
        } else {
            16
        }),
        "--depth",
        1,
        64,
    )? as usize;
    let iterations = range(iterations.unwrap_or(1000), "--iterations", 1, 1000000)?;
    let warmup = range(warmup.unwrap_or(100), "--warmup", 0, 1000000)?;
    let timeout_ms = range(timeout.unwrap_or(15000), "--timeout-ms", 1, 3600000)?;
    Ok(Run {
        role,
        mode,
        local,
        peer,
        port,
        bytes,
        depth,
        iterations,
        warmup,
        timeout_ms,
        json,
    })
}

fn rdma(role: bench::Role, args: &[String]) -> Result<u8, String> {
    let o = parse_run(role, args)?;
    let config = bench::Config {
        mode: o.mode,
        bytes: o.bytes,
        depth: o.depth,
        iterations: o.iterations as u32,
        warmup: o.warmup as u32,
    };
    config.validate()?;
    let local_port = if matches!(role, bench::Role::Client) {
        0
    } else {
        o.port
    };
    let local = SocketAddrV4::new(o.local, local_port);
    let runtime = discovery::Runtime::new()?;
    let adapter = runtime.open(SocketAddr::V4(SocketAddrV4::new(o.local, 0)))?;
    let native = endpoint::NativeConfig {
        local,
        peer: o.peer.map(|ip| SocketAddrV4::new(ip, o.port)),
        message_len: o.bytes,
        depth: o.depth,
        timeout: Duration::from_millis(o.timeout_ms),
    };
    let mut endpoint =
        endpoint::NativeEndpoint::new(&adapter, native).map_err(|e| e.to_string())?;
    endpoint.start().map_err(|e| e.to_string())?;
    let summary = bench::run(&config, o.role, &mut endpoint)?;
    drop(endpoint);
    emit(&o, &summary)
}

fn emit(o: &Run, s: &bench::Summary) -> Result<u8, String> {
    let role = if matches!(o.role, bench::Role::Client) {
        "client"
    } else {
        "server"
    };
    let mode = if matches!(o.mode, bench::Mode::Latency) {
        "latency"
    } else {
        "throughput"
    };
    let direction = if matches!(o.mode, bench::Mode::Latency) {
        "round-trip (full RTT)"
    } else {
        "client-to-server"
    };
    let mut text = format!("transport: networkdirect-v2\nrole: {role}\nmode: {mode}\ndirection: {direction}\nmessage bytes: {}\ndepth: {}\niterations: {}\nwarmup: {}\nverified: {}\n", o.bytes, o.depth, o.iterations, o.warmup, o.iterations);
    let mut out = json!({"schema_version":1,"local_address":o.local,"peer_address":o.peer,"port":o.port,"transport":"networkdirect-v2","role":role,"mode":mode,"direction":direction,"message_bytes":o.bytes,"depth":o.depth,"iterations":o.iterations,"warmup":o.warmup,"verified":o.iterations});
    if matches!(o.role, bench::Role::Client) {
        let elapsed = s.elapsed_ns;
        out["elapsed_ns"] = json!(elapsed);
        text.push_str(&format!("elapsed: {elapsed} ns\n"));
        if matches!(o.mode, bench::Mode::Latency) {
            let p50 = s.p50_ns;
            let p99 = s.p99_ns;
            out["latency_full_rtt_ns"] = json!({"p50": p50, "p99": p99});
            text.push_str(&format!("latency (full RTT): p50={p50} ns p99={p99} ns\n"));
        } else {
            if elapsed == 0 {
                return Err("throughput elapsed_ns is zero".into());
            }
            let rate = s.payload_bytes as f64 * 1e9 / elapsed as f64;
            out["payload_bytes"] = json!(s.payload_bytes);
            out["credit_bytes_per_window"] = json!(bench::MIN_BYTES);
            out["throughput_payload_bytes_per_sec"] = json!(rate);
            text.push_str(&format!("payload throughput: {rate:.2} bytes/sec\n"));
        }
    }
    if o.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?
        );
    } else {
        print!("{text}");
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn probe_args(v: &[&str]) -> Result<Probe, String> {
        parse_probe(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }
    fn run(role: bench::Role, v: &[&str]) -> Result<Run, String> {
        parse_run(role, &v.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }
    #[test]
    fn cli_probe_and_scoped_ipv6() {
        let opts = probe_args(&["--json", "--require", "--local", "fe80::1%7"])
            .ok()
            .unwrap();
        assert!(opts.json && opts.require);
        assert_eq!(parse_ip("[2001:db8::1]"), parse_ip("2001:db8::1"));
        assert!(matches!(opts.local, Some(SocketAddr::V6(v)) if v.scope_id() == 7));
        assert!(
            probe_args(&["--json", "--json"]).is_err()
                && probe_args(&["--port", "1"]).is_err()
                && parse_ip("192.0.2.1").is_some()
        );
    }
    #[test]
    fn cli_bench_defaults_and_validation() {
        let base = [
            "--local", "10.0.0.1", "--peer", "10.0.0.2", "--port", "4791",
        ];
        let latency = run(bench::Role::Client, &base).ok().unwrap();
        assert_eq!(
            (
                latency.bytes,
                latency.depth,
                latency.iterations,
                latency.warmup
            ),
            (4096, 1, 1000, 100)
        );
        let mut t = base.to_vec();
        t.extend(["--mode", "throughput"]);
        assert_eq!(run(bench::Role::Client, &t).ok().unwrap().depth, 16);
        let server = ["--local", "10.0.0.1", "--port", "4791"];
        for bad in ["0.0.0.0", "224.0.0.1", "255.255.255.255"] {
            let mut v = server.to_vec();
            v[1] = bad;
            assert!(run(bench::Role::Server, &v).is_err());
        }
        assert!(run(
            bench::Role::Server,
            &["--local", "10.0.0.1", "--port", "4791", "--peer", "10.0.0.2"]
        )
        .is_err());
        assert!(run(
            bench::Role::Server,
            &["--local", "10.0.0.1", "--port", "4791", "--size", "63"]
        )
        .is_err());
        assert!(run(
            bench::Role::Server,
            &["--local", "10.0.0.1", "--port", "4791", "--port", "4792"]
        )
        .is_err());
    }
}
