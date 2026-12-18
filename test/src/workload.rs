//! The workload and its client. `/test workload serve <port>` answers every
//! HTTP request with its own pod name (`POD_NAME`, else `HOSTNAME`), so a reply says *which*
//! backend a Service reached. [`probe`] is the other end, run from this Job's
//! own pod — itself a pod on the network under test.
//!
//! `GET /connect/<ip>:<port>` makes the workload itself probe another
//! workload and answer `reached <name>` or `unreachable <why>`: how the `vlan`
//! suite tests from *inside* a pod on a VLAN, where this Job's pod is not.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// This pod's name: `POD_NAME` (the downward API, set by `objects::pod_spec`),
/// else `HOSTNAME`, which upstream's kubelet sets to the pod name but
/// rustkube-node sets to the container's (rustkube-node#320).
pub fn own_name() -> String {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    var(crate::objects::POD_NAME_ENV)
        .or_else(|| var("HOSTNAME"))
        .unwrap_or_else(|| "unknown".into())
}

/// Serve until SIGTERM (exit 0). Exits 2 if it cannot listen.
pub async fn serve(port: u16) -> i32 {
    let name = own_name();
    let listener = match TcpListener::bind(("0.0.0.0", port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("listen :{port}: {e}");
            return 2;
        }
    };
    eprintln!("serving {name} on :{port}");
    // As PID 1 there is no default SIGTERM action: exit on it explicitly, so
    // a pod (or `podman stop`) ends at once instead of at the kill timeout.
    let mut term = match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("SIGTERM handler: {e}");
            return 2;
        }
    };
    loop {
        let accepted = tokio::select! {
            a = listener.accept() => a,
            _ = term.recv() => return 0,
        };
        let Ok((mut s, _)) = accepted else { continue };
        let name = name.clone();
        tokio::spawn(async move {
            // Read the request head (bounded); a bare TCP check sends none.
            let mut buf = [0u8; 4096];
            let mut seen = Vec::new();
            while !seen.windows(4).any(|w| w == b"\r\n\r\n") && seen.len() < 16384 {
                match tokio::time::timeout(Duration::from_secs(5), s.read(&mut buf)).await {
                    Ok(Ok(n)) if n > 0 => seen.extend_from_slice(&buf[..n]),
                    _ => return,
                }
            }
            let body = match connect_target(&seen) {
                Some(target) => connect_from_here(&target).await,
                None => format!("{name}\n"),
            };
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            let _ = s.write_all(resp.as_bytes()).await;
            let _ = s.shutdown().await;
        });
    }
}

/// The `<ip>:<port>` of a `GET /connect/<ip>:<port>` request head.
pub fn connect_target(head: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(head);
    let path = text.lines().next()?.split_whitespace().nth(1)?;
    path.strip_prefix("/connect/")
        .filter(|t| !t.is_empty())
        .map(str::to_string)
}

/// Probe `target` from this pod: `reached <name>` or `unreachable <why>`.
async fn connect_from_here(target: &str) -> String {
    let addr = match target.parse::<SocketAddr>() {
        Ok(a) => a,
        Err(_) => return format!("unreachable {target:?} is not ip:port\n"),
    };
    match probe(addr, Duration::from_secs(3)).await {
        Ok((n, _)) => format!("reached {n}\n"),
        Err(e) => format!("unreachable {e}\n"),
    }
}

/// One HTTP GET of `/` to `addr`: the name the workload answered with, and
/// how long the round trip took (connect included).
pub async fn probe(addr: SocketAddr, timeout: Duration) -> Result<(String, Duration), String> {
    get(addr, "/", timeout).await
}

/// One HTTP GET of `path` to `addr`: the reply's body, and the round trip.
pub async fn get(
    addr: SocketAddr,
    path: &str,
    timeout: Duration,
) -> Result<(String, Duration), String> {
    let t = Instant::now();
    let fut = async {
        let mut s = TcpStream::connect(addr)
            .await
            .map_err(|e| format!("connect {addr}: {e}"))?;
        s.write_all(
            format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .await
        .map_err(|e| format!("write {addr}: {e}"))?;
        let mut out = Vec::new();
        s.read_to_end(&mut out)
            .await
            .map_err(|e| format!("read {addr}: {e}"))?;
        parse(&out).map_err(|e| format!("{addr}: {e}"))
    };
    match tokio::time::timeout(timeout, fut).await {
        Ok(Ok(name)) => Ok((name, t.elapsed())),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(format!("{addr}: no answer in {} ms", timeout.as_millis())),
    }
}

/// Probe until the answer satisfies `want`, or `deadline`. Returns the last
/// answer that did, or the last error.
pub async fn probe_until(
    addr: SocketAddr,
    deadline: Instant,
    want: impl Fn(&str) -> bool,
) -> Result<(String, Duration), String> {
    loop {
        let last = match probe(addr, Duration::from_secs(3)).await {
            Ok((n, d)) if want(&n) => return Ok((n, d)),
            Ok((n, _)) => format!("{addr} answered {n:?}"),
            Err(e) => e,
        };
        if Instant::now() >= deadline {
            return Err(last);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// The body of a `200` reply, trimmed.
pub fn parse(raw: &[u8]) -> Result<String, String> {
    let text = String::from_utf8_lossy(raw);
    let (head, body) = text.split_once("\r\n\r\n").ok_or("no HTTP reply")?;
    let status = head.lines().next().unwrap_or("");
    if status.split_whitespace().nth(1) != Some("200") {
        return Err(format!("status {status:?}"));
    }
    Ok(body.trim().to_string())
}

/// `ip:port`, for an IPv4 or IPv6 address as the API writes it.
pub fn addr(ip: &str, port: u16) -> Result<SocketAddr, String> {
    let ip: std::net::IpAddr = ip.parse().map_err(|_| format!("{ip:?} is not an IP"))?;
    Ok(SocketAddr::new(ip, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_parse_to_the_pod_name() {
        assert_eq!(
            parse(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\npod-a\n").unwrap(),
            "pod-a"
        );
        assert!(parse(b"HTTP/1.1 503 Service Unavailable\r\n\r\n").is_err());
        assert!(parse(b"garbage").is_err());
    }

    #[test]
    fn addresses_take_both_families() {
        assert_eq!(
            addr("10.244.0.7", 8080).unwrap().to_string(),
            "10.244.0.7:8080"
        );
        assert_eq!(addr("fd00::7", 80).unwrap().to_string(), "[fd00::7]:80");
        assert!(addr("pod-a", 80).is_err());
    }

    #[test]
    fn connect_requests_name_their_target() {
        assert_eq!(
            connect_target(b"GET /connect/10.250.0.2:8080 HTTP/1.1\r\n\r\n").as_deref(),
            Some("10.250.0.2:8080")
        );
        assert_eq!(connect_target(b"GET / HTTP/1.1\r\n\r\n"), None);
        assert_eq!(connect_target(b"GET /connect/ HTTP/1.1\r\n\r\n"), None);
        assert_eq!(connect_target(b""), None);
    }

    #[tokio::test]
    async fn a_workload_probes_another_on_request() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        tokio::spawn(serve(port));
        let a = addr("127.0.0.1", port).unwrap();
        probe_until(a, Instant::now() + Duration::from_secs(5), |_| true)
            .await
            .unwrap();
        let (body, _) = get(
            a,
            &format!("/connect/127.0.0.1:{port}"),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(body, format!("reached {}", own_name()));
        // Port 1 on loopback: nothing listens.
        let (body, _) = get(a, "/connect/127.0.0.1:1", Duration::from_secs(5))
            .await
            .unwrap();
        assert!(body.starts_with("unreachable"), "{body}");
    }

    #[tokio::test]
    async fn serve_and_probe_round_trip() {
        // Find a free port, then serve on it.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        tokio::spawn(serve(port));
        let a = addr("127.0.0.1", port).unwrap();
        let (name, _) = probe_until(a, Instant::now() + Duration::from_secs(5), |_| true)
            .await
            .unwrap();
        assert_eq!(name, own_name());
    }
}
